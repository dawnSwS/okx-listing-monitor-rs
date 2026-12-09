use crate::fetcher::{fetch_all_announcements, Announcement, Category, FetchReport, RouteMode};
use eframe::egui;
use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const EMBEDDED_CJK_FONT: &[u8] = include_bytes!("../assets/cjk.ttc");

pub struct OkxMonitorApp {
    items: Vec<Announcement>,
    known_titles: HashSet<String>,
    selected_category: Category,
    route_mode: RouteMode,
    route_summary: String,
    keyword: String,
    auto_refresh_secs: u64,
    last_refresh: Option<Instant>,
    last_refresh_label: String,
    geo_warning: Option<String>,
    errors: Vec<String>,
    is_loading: bool,
    copied_hint: Option<(String, Instant)>,
    rx: Option<Receiver<FetchReport>>,
}

impl OkxMonitorApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_cjk_fonts(&cc.egui_ctx);
        setup_mobile_style(&cc.egui_ctx);

        let mut app = Self {
            items: Vec::new(),
            known_titles: HashSet::new(),
            selected_category: Category::All,
            route_mode: RouteMode::Auto,
            route_summary: "等待首次拉取".to_string(),
            keyword: String::new(),
            auto_refresh_secs: 60,
            last_refresh: None,
            last_refresh_label: "尚未刷新".to_string(),
            geo_warning: None,
            errors: Vec::new(),
            is_loading: false,
            copied_hint: None,
            rx: None,
        };
        app.trigger_fetch();
        app
    }

    fn trigger_fetch(&mut self) {
        if self.is_loading {
            return;
        }
        self.is_loading = true;
        let mode = self.route_mode;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let report = fetch_all_announcements(mode);
            let _ = tx.send(report);
        });
    }

    fn poll_fetch_result(&mut self) {
        let result = match &self.rx {
            Some(rx) => rx.try_recv().ok(),
            None => None,
        };

        if let Some(mut report) = result {
            let is_first_load = self.known_titles.is_empty();
            for item in &mut report.items {
                if !is_first_load && !self.known_titles.contains(&item.title) {
                    item.is_new = true;
                }
                self.known_titles.insert(item.title.clone());
            }

            self.items = report.items;
            self.geo_warning = report.geo_warning;
            self.route_summary = report.route_summary;
            self.errors = report.errors;
            self.last_refresh_label = report.fetched_at;
            self.last_refresh = Some(Instant::now());
            self.is_loading = false;
            self.rx = None;
        }
    }
}

impl eframe::App for OkxMonitorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_fetch_result();

        if self.auto_refresh_secs > 0 && !self.is_loading {
            if let Some(last) = self.last_refresh {
                if last.elapsed() >= Duration::from_secs(self.auto_refresh_secs) {
                    self.trigger_fetch();
                }
            }
        }

        ctx.request_repaint_after(Duration::from_secs(1));

        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.add_space(32.0);
            ui.horizontal_wrapped(|ui| {
                ui.heading("OKX 新币打新监控");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn_text = if self.is_loading { "刷新中..." } else { "立即刷新" };
                    if ui
                        .add_enabled(!self.is_loading, egui::Button::new(btn_text))
                        .clicked()
                    {
                        self.trigger_fetch();
                    }
                });
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("更新: {}", self.last_refresh_label));
                ui.separator();
                ui.weak(format!("线路: {}", self.route_summary));
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("源:");
                for mode in [RouteMode::Auto, RouteMode::MirrorOnly, RouteMode::WorkerOnly] {
                    if ui
                        .selectable_label(self.route_mode == mode, mode.label())
                        .clicked()
                    {
                        self.route_mode = mode;
                        self.trigger_fetch();
                    }
                }
                ui.separator();
                ui.label("轮询:");
                for &(secs, text) in &[(30, "30s"), (60, "60s"), (300, "5m"), (0, "关")] {
                    if ui
                        .selectable_label(self.auto_refresh_secs == secs, text)
                        .clicked()
                    {
                        self.auto_refresh_secs = secs;
                    }
                }
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for cat in [
                    Category::All,
                    Category::NewListings,
                    Category::Jumpstart,
                    Category::Latest,
                ] {
                    if ui
                        .selectable_label(self.selected_category == cat, cat.label())
                        .clicked()
                    {
                        self.selected_category = cat;
                    }
                }
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("筛选:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.keyword)
                        .hint_text("输入币种或关键词，如 Jumpstart / USDT")
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(6.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(warn) = &self.geo_warning {
                egui::Frame::group(ui.style())
                    .fill(egui::Color32::from_rgb(70, 48, 18))
                    .show(ui, |ui| {
                        ui.colored_label(egui::Color32::from_rgb(255, 210, 120), warn);
                    });
                ui.add_space(6.0);
            }

            if !self.errors.is_empty() {
                egui::Frame::group(ui.style())
                    .fill(egui::Color32::from_rgb(72, 24, 24))
                    .show(ui, |ui| {
                        for err in &self.errors {
                            ui.colored_label(egui::Color32::from_rgb(255, 160, 160), err);
                        }
                    });
                ui.add_space(6.0);
            }

            if let Some((msg, at)) = &self.copied_hint {
                if at.elapsed() < Duration::from_secs(3) {
                    ui.colored_label(egui::Color32::LIGHT_GREEN, msg);
                    ui.add_space(4.0);
                }
            }

            let kw = self.keyword.trim().to_lowercase();
            let filtered: Vec<&Announcement> = self
                .items
                .iter()
                .filter(|item| {
                    (self.selected_category == Category::All
                        || item.category == self.selected_category)
                        && (kw.is_empty() || item.title.to_lowercase().contains(&kw))
                })
                .collect();

            if filtered.is_empty() {
                ui.add_space(24.0);
                if self.is_loading {
                    ui.label("正在拉取 OKX 公告（镜像站优先，失败自动切换 CF 中转）...");
                } else {
                    ui.label("暂无匹配的公告，请点击“立即刷新”或切换数据源线路。");
                }
                return;
            }

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for item in filtered {
                        egui::Frame::group(ui.style())
                            .inner_margin(egui::Margin::same(10))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    if item.is_new {
                                        ui.colored_label(
                                            egui::Color32::from_rgb(80, 230, 140),
                                            "[NEW]",
                                        );
                                    }
                                    let tag_color = match item.category {
                                        Category::Jumpstart => egui::Color32::from_rgb(255, 185, 70),
                                        Category::NewListings => {
                                            egui::Color32::from_rgb(100, 195, 255)
                                        }
                                        _ => egui::Color32::LIGHT_GRAY,
                                    };
                                    ui.colored_label(
                                        tag_color,
                                        format!("[{}]", item.category.short_tag()),
                                    );
                                    if !item.published.is_empty() {
                                        ui.weak(&item.published);
                                    }
                                });

                                ui.add_space(4.0);
                                ui.label(egui::RichText::new(&item.title).size(16.0).strong());
                                ui.add_space(4.0);

                                ui.horizontal(|ui| {
                                    if ui.button("复制链接").clicked() {
                                        ctx.copy_text(item.url.clone());
                                        self.copied_hint = Some((
                                            "已复制公告链接到剪贴板".to_string(),
                                            Instant::now(),
                                        ));
                                    }
                                    ui.hyperlink_to("浏览器打开", &item.url);
                                });
                            });
                        ui.add_space(6.0);
                    }
                    ui.add_space(28.0);
                });
        });
    }
}

fn setup_cjk_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "cjk_fallback".to_owned(),
        egui::FontData::from_static(EMBEDDED_CJK_FONT).into(),
    );
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "cjk_fallback".to_owned());
    fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .push("cjk_fallback".to_owned());
    ctx.set_fonts(fonts);
}

fn setup_mobile_style(ctx: &egui::Context) {
    ctx.set_visuals(egui::Visuals::dark());
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 7.0);
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::new(15.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::new(14.0, egui::FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Heading,
        egui::FontId::new(20.0, egui::FontFamily::Proportional),
    );
    ctx.set_style(style);
}
