use crate::fetcher::{
    fetch_all_announcements, Announcement, Category, FetchReport, ListingTimeInfo, RouteMode,
    TimeFilter,
};
use chrono::Utc;
use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const EMBEDDED_CJK_FONT: &[u8] = include_bytes!("../assets/cjk.ttc");

// 现代暗黑金融配色板
const BG_CANVAS: egui::Color32 = egui::Color32::from_rgb(11, 15, 23);
const BG_PANEL: egui::Color32 = egui::Color32::from_rgb(15, 21, 32);
const BG_CARD: egui::Color32 = egui::Color32::from_rgb(20, 27, 40);
const BG_CARD_UPCOMING: egui::Color32 = egui::Color32::from_rgb(18, 34, 34);
const BORDER_SUBTLE: egui::Color32 = egui::Color32::from_rgb(35, 47, 68);
const BORDER_UPCOMING: egui::Color32 = egui::Color32::from_rgb(22, 163, 114);
const TEXT_PRIMARY: egui::Color32 = egui::Color32::from_rgb(241, 245, 249);
const TEXT_MUTED: egui::Color32 = egui::Color32::from_rgb(148, 163, 184);
const ACCENT_GREEN: egui::Color32 = egui::Color32::from_rgb(52, 211, 153);
const ACCENT_AMBER: egui::Color32 = egui::Color32::from_rgb(251, 191, 36);
const ACCENT_BLUE: egui::Color32 = egui::Color32::from_rgb(56, 189, 248);

pub struct OkxMonitorApp {
    items: Vec<Announcement>,
    detail_cache: HashMap<String, ListingTimeInfo>,
    known_titles: HashSet<String>,
    selected_category: Category,
    route_mode: RouteMode,
    time_filter: TimeFilter,
    hide_already_listed: bool,
    hide_unknown_time: bool,
    show_settings: bool,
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
        setup_mobile_theme(&cc.egui_ctx);

        let mut app = Self {
            items: Vec::new(),
            detail_cache: HashMap::new(),
            known_titles: HashSet::new(),
            selected_category: Category::All,
            route_mode: RouteMode::Auto,
            time_filter: TimeFilter::Days7,
            hide_already_listed: true,
            hide_unknown_time: false,
            show_settings: false,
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
        let cache_clone = self.detail_cache.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let report = fetch_all_announcements(mode, cache_clone);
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
            self.detail_cache = report.detail_cache;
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
        let now_ts = Utc::now().timestamp();

        // 统计待上市 / 已屏蔽数量
        let upcoming_count = self
            .items
            .iter()
            .filter(|i| i.countdown_secs(now_ts).is_some())
            .count();
        let listed_count = self
            .items
            .iter()
            .filter(|i| i.is_already_listed(now_ts))
            .count();

        let top_frame = egui::Frame::new()
            .fill(BG_PANEL)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .stroke(egui::Stroke::new(1.0, BORDER_SUBTLE));

        egui::TopBottomPanel::top("top_bar")
            .frame(top_frame)
            .show(ctx, |ui| {
                // 预留安卓状态栏安全距离
                ui.add_space(28.0);

                // 第 1 行：品牌标题 + 刷新与设置按钮
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("OKX 新币打新监控")
                            .size(21.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let refresh_btn = egui::Button::new(
                            egui::RichText::new(if self.is_loading { "刷新中..." } else { "刷新" })
                                .strong()
                                .color(BG_CANVAS),
                        )
                        .fill(if self.is_loading {
                            TEXT_MUTED
                        } else {
                            ACCENT_GREEN
                        })
                        .corner_radius(8.0);

                        if ui.add_enabled(!self.is_loading, refresh_btn).clicked() {
                            self.trigger_fetch();
                        }

                        let cfg_text = if self.show_settings { "收起设置" } else { "设置" };
                        let cfg_btn = egui::Button::new(
                            egui::RichText::new(cfg_text).color(TEXT_PRIMARY),
                        )
                        .fill(BG_CARD)
                        .stroke(egui::Stroke::new(1.0, BORDER_SUBTLE))
                        .corner_radius(8.0);
                        if ui.add(cfg_btn).clicked() {
                            self.show_settings = !self.show_settings;
                        }
                    });
                });

                ui.add_space(6.0);

                // 第 2 行：状态摘要条
                ui.horizontal_wrapped(|ui| {
                    pill_badge(
                        ui,
                        &format!("待上市 {upcoming_count}"),
                        ACCENT_GREEN,
                        egui::Color32::from_rgb(16, 48, 38),
                    );
                    if self.hide_already_listed {
                        pill_badge(
                            ui,
                            &format!("已屏蔽上市 {listed_count}"),
                            TEXT_MUTED,
                            BG_CARD,
                        );
                    }
                    ui.label(
                        egui::RichText::new(format!(
                            "更新 {} · {}",
                            self.last_refresh_label, self.route_summary
                        ))
                        .size(12.5)
                        .color(TEXT_MUTED),
                    );
                });

                ui.add_space(8.0);

                // 第 3 行：核心过滤（屏蔽已上市 + 时间窗口）
                ui.horizontal_wrapped(|ui| {
                    let toggle_label = if self.hide_already_listed {
                        "● 屏蔽已上市"
                    } else {
                        "○ 显示已上市"
                    };
                    let toggle_btn = egui::Button::new(
                        egui::RichText::new(toggle_label)
                            .size(13.5)
                            .color(if self.hide_already_listed {
                                ACCENT_GREEN
                            } else {
                                TEXT_MUTED
                            }),
                    )
                    .fill(if self.hide_already_listed {
                        egui::Color32::from_rgb(16, 48, 38)
                    } else {
                        BG_CARD
                    })
                    .stroke(egui::Stroke::new(
                        1.0,
                        if self.hide_already_listed {
                            BORDER_UPCOMING
                        } else {
                            BORDER_SUBTLE
                        },
                    ))
                    .corner_radius(16.0);

                    if ui.add(toggle_btn).clicked() {
                        self.hide_already_listed = !self.hide_already_listed;
                    }

                    let unk_label = if self.hide_unknown_time {
                        "● 屏蔽无开盘时间"
                    } else {
                        "○ 含无开盘时间"
                    };
                    let unk_btn = egui::Button::new(
                        egui::RichText::new(unk_label)
                            .size(13.0)
                            .color(if self.hide_unknown_time {
                                ACCENT_AMBER
                            } else {
                                TEXT_MUTED
                            }),
                    )
                    .fill(if self.hide_unknown_time {
                        egui::Color32::from_rgb(56, 42, 14)
                    } else {
                        BG_CARD
                    })
                    .stroke(egui::Stroke::new(
                        1.0,
                        if self.hide_unknown_time {
                            ACCENT_AMBER
                        } else {
                            BORDER_SUBTLE
                        },
                    ))
                    .corner_radius(16.0);

                    if ui.add(unk_btn).clicked() {
                        self.hide_unknown_time = !self.hide_unknown_time;
                    }

                    ui.separator();

                    for tf in [
                        TimeFilter::Days3,
                        TimeFilter::Days7,
                        TimeFilter::Days30,
                        TimeFilter::All,
                    ] {
                        let active = self.time_filter == tf;
                        let btn = egui::Button::new(
                            egui::RichText::new(tf.label()).size(13.0).color(if active {
                                TEXT_PRIMARY
                            } else {
                                TEXT_MUTED
                            }),
                        )
                        .fill(if active {
                            egui::Color32::from_rgb(30, 58, 95)
                        } else {
                            BG_CARD
                        })
                        .corner_radius(14.0);
                        if ui.add(btn).clicked() {
                            self.time_filter = tf;
                        }
                    }
                });

                ui.add_space(6.0);

                // 第 4 行：分类标签
                ui.horizontal_wrapped(|ui| {
                    for cat in [
                        Category::All,
                        Category::NewListings,
                        Category::Jumpstart,
                        Category::Latest,
                    ] {
                        let active = self.selected_category == cat;
                        let btn = egui::Button::new(
                            egui::RichText::new(cat.label())
                                .size(13.5)
                                .strong()
                                .color(if active { BG_CANVAS } else { TEXT_PRIMARY }),
                        )
                        .fill(if active { ACCENT_BLUE } else { BG_CARD })
                        .corner_radius(8.0);
                        if ui.add(btn).clicked() {
                            self.selected_category = cat;
                        }
                    }
                });

                // 可折叠高级设置（线路、轮询、搜索框）
                if self.show_settings {
                    ui.add_space(8.0);
                    egui::Frame::new()
                        .fill(BG_CARD)
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::same(10))
                        .stroke(egui::Stroke::new(1.0, BORDER_SUBTLE))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(egui::RichText::new("数据源:").color(TEXT_MUTED));
                                for mode in
                                    [RouteMode::Auto, RouteMode::MirrorOnly, RouteMode::WorkerOnly]
                                {
                                    if ui
                                        .selectable_label(self.route_mode == mode, mode.label())
                                        .clicked()
                                    {
                                        self.route_mode = mode;
                                        self.trigger_fetch();
                                    }
                                }
                            });

                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(egui::RichText::new("自动轮询:").color(TEXT_MUTED));
                                for &(secs, text) in &[(30, "30s"), (60, "60s"), (300, "5m"), (0, "关")]
                                {
                                    if ui
                                        .selectable_label(self.auto_refresh_secs == secs, text)
                                        .clicked()
                                    {
                                        self.auto_refresh_secs = secs;
                                    }
                                }
                            });

                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("关键词:").color(TEXT_MUTED));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.keyword)
                                        .hint_text("过滤币种或关键词，如 USDT / Jumpstart")
                                        .desired_width(f32::INFINITY),
                                );
                            });
                        });
                }
            });

        let central_frame = egui::Frame::new()
            .fill(BG_CANVAS)
            .inner_margin(egui::Margin::symmetric(14, 10));

        egui::CentralPanel::default()
            .frame(central_frame)
            .show(ctx, |ui| {
                if let Some(warn) = &self.geo_warning {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(56, 38, 12))
                        .stroke(egui::Stroke::new(1.0, ACCENT_AMBER))
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.colored_label(ACCENT_AMBER, warn);
                        });
                    ui.add_space(8.0);
                }

                if !self.errors.is_empty() {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(58, 20, 24))
                        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(239, 68, 68)))
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            for err in &self.errors {
                                ui.colored_label(egui::Color32::from_rgb(252, 165, 165), err);
                            }
                        });
                    ui.add_space(8.0);
                }

                if let Some((msg, at)) = &self.copied_hint {
                    if at.elapsed() < Duration::from_secs(3) {
                        ui.colored_label(ACCENT_GREEN, msg);
                        ui.add_space(6.0);
                    }
                }

                let kw = self.keyword.trim().to_lowercase();
                let max_age = self.time_filter.max_age_secs();

                let filtered: Vec<&Announcement> = self
                    .items
                    .iter()
                    .filter(|item| {
                        // 1. 分类过滤
                        if self.selected_category != Category::All
                            && item.category != self.selected_category
                        {
                            return false;
                        }
                        // 2. 关键词过滤
                        if !kw.is_empty() && !item.title.to_lowercase().contains(&kw) {
                            return false;
                        }
                        // 3. 屏蔽已上市
                        if self.hide_already_listed && item.is_already_listed(now_ts) {
                            return false;
                        }
                        // 3.5 屏蔽未标明开盘时间的公告
                        if self.hide_unknown_time && item.listing_ts.is_none() {
                            return false;
                        }
                        // 4. 发布时间窗口过滤（待上市的始终保留，不受发布时间窗误杀）
                        if let (Some(limit), None) = (max_age, item.countdown_secs(now_ts)) {
                            if let Some(pts) = item.published_ts {
                                if now_ts - pts > limit {
                                    return false;
                                }
                            }
                        }
                        true
                    })
                    .collect();

                if filtered.is_empty() {
                    ui.add_space(32.0);
                    ui.vertical_centered(|ui| {
                        if self.is_loading {
                            ui.label(
                                egui::RichText::new("正在拉取公告并解析详细上市时间...")
                                    .size(15.5)
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            ui.label(
                                egui::RichText::new("当前筛选条件下暂无公告")
                                    .size(16.0)
                                    .color(TEXT_PRIMARY),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(
                                    "可点击顶部「屏蔽已上市」或放宽时间范围查看历史公告",
                                )
                                .size(13.5)
                                .color(TEXT_MUTED),
                            );
                        }
                    });
                    return;
                }

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for item in filtered {
                            let countdown = item.countdown_secs(now_ts);
                            let is_upcoming = countdown.is_some();
                            let is_listed = item.is_already_listed(now_ts);

                            let card_frame = egui::Frame::new()
                                .fill(if is_upcoming {
                                    BG_CARD_UPCOMING
                                } else {
                                    BG_CARD
                                })
                                .stroke(egui::Stroke::new(
                                    if is_upcoming { 1.4 } else { 1.0 },
                                    if is_upcoming {
                                        BORDER_UPCOMING
                                    } else {
                                        BORDER_SUBTLE
                                    },
                                ))
                                .corner_radius(12.0)
                                .inner_margin(egui::Margin::same(12));

                            card_frame.show(ui, |ui| {
                                // 顶部徽章行
                                ui.horizontal_wrapped(|ui| {
                                    if item.is_new {
                                        pill_badge(
                                            ui,
                                            "NEW",
                                            BG_CANVAS,
                                            ACCENT_GREEN,
                                        );
                                    }

                                    let (cat_fg, cat_bg) = match item.category {
                                        Category::Jumpstart => (
                                            ACCENT_AMBER,
                                            egui::Color32::from_rgb(66, 46, 12),
                                        ),
                                        Category::NewListings => (
                                            ACCENT_BLUE,
                                            egui::Color32::from_rgb(14, 45, 70),
                                        ),
                                        _ => (TEXT_MUTED, egui::Color32::from_rgb(30, 38, 52)),
                                    };
                                    pill_badge(ui, item.category.short_tag(), cat_fg, cat_bg);

                                    if let Some(secs) = countdown {
                                        pill_badge(
                                            ui,
                                            &format!("待上市 · {}", format_countdown(secs)),
                                            ACCENT_GREEN,
                                            egui::Color32::from_rgb(14, 58, 44),
                                        );
                                    } else if is_listed {
                                        pill_badge(
                                            ui,
                                            "已上市",
                                            TEXT_MUTED,
                                            egui::Color32::from_rgb(35, 42, 54),
                                        );
                                    } else {
                                        pill_badge(
                                            ui,
                                            "未标明开盘时间",
                                            TEXT_MUTED,
                                            egui::Color32::from_rgb(28, 35, 48),
                                        );
                                    }
                                });

                                ui.add_space(6.0);

                                // 公告标题
                                ui.label(
                                    egui::RichText::new(&item.title)
                                        .size(16.5)
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                );

                                ui.add_space(6.0);

                                // 详细上市时间 + 发布时间
                                if let Some(lt) = &item.listing_time_text {
                                    ui.label(
                                        egui::RichText::new(format!("上市时间: {lt}"))
                                            .size(13.5)
                                            .strong()
                                            .color(if is_upcoming {
                                                ACCENT_GREEN
                                            } else {
                                                TEXT_MUTED
                                            }),
                                    );
                                }
                                if !item.published.is_empty() {
                                    ui.label(
                                        egui::RichText::new(format!("发布时间: {}", item.published))
                                            .size(12.5)
                                            .color(TEXT_MUTED),
                                    );
                                }

                                ui.add_space(8.0);

                                // 底部操作按钮
                                ui.horizontal(|ui| {
                                    let copy_btn = egui::Button::new(
                                        egui::RichText::new("复制链接")
                                            .size(13.0)
                                            .color(TEXT_PRIMARY),
                                    )
                                    .fill(BG_PANEL)
                                    .stroke(egui::Stroke::new(1.0, BORDER_SUBTLE))
                                    .corner_radius(8.0);

                                    if ui.add(copy_btn).clicked() {
                                        ctx.copy_text(item.url.clone());
                                        self.copied_hint = Some((
                                            "已复制公告链接到剪贴板".to_string(),
                                            Instant::now(),
                                        ));
                                    }

                                    ui.hyperlink_to(
                                        egui::RichText::new("打开公告原文 ↗")
                                            .size(13.5)
                                            .color(ACCENT_BLUE),
                                        &item.url,
                                    );
                                });
                            });
                            ui.add_space(10.0);
                        }
                        ui.add_space(32.0);
                    });
            });
    }
}

fn pill_badge(ui: &mut egui::Ui, text: &str, fg: egui::Color32, bg: egui::Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(12.0).strong().color(fg));
        });
}

fn format_countdown(secs: i64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    let rem_s = secs % 60;
    if days > 0 {
        format!("{days}天 {hours}小时 {mins}分")
    } else if hours > 0 {
        format!("{hours}小时 {mins}分")
    } else {
        format!("{mins}分 {rem_s}秒")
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

fn setup_mobile_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_CANVAS;
    visuals.window_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.inactive.bg_fill = BG_CARD;
    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(30, 41, 59);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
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
