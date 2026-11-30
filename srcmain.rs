// Скрывает консольное окно в release-сборке на Windows
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, Margin, RichText, Rounding, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

// Палитра полностью соответствует оригиналу
const PRIMARY_COLOR: Color32 = Color32::from_rgb(0x00, 0xff, 0x88);
const BACKGROUND_DARK: Color32 = Color32::from_rgb(0x0f, 0x0f, 0x0f);
const BACKGROUND_MEDIUM: Color32 = Color32::from_rgb(0x1a, 0x1a, 0x1a);
const BACKGROUND_LIGHT: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2a);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xb0, 0xb0, 0xb0);
const CARD_COLOR: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);

const LAUNCHER_VERSION: &str = "0.6 BETA";
const SETTINGS_FILE: &str = "99squad_settings.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Settings {
    download_path: String,
    auto_update: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            download_path: r"D:\99SQUAD_APPS".to_string(),
            auto_update: true,
        }
    }
}

#[derive(Debug, Clone)]
struct AppInfo {
    id: &'static str,
    name: &'static str,
    version: &'static str,
    description: &'static str,
    category: &'static str,
    rating: f32,
    downloads: &'static str,
    size: &'static str,
    developer: &'static str,
    price: &'static str,
    features: Vec<&'static str>,
    requirements: Vec<&'static str>,
    file_name: &'static str,
    #[allow(dead_code)]
    gdrive_url: &'static str,
    gdrive_id: &'static str,
    installed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Home,
    Installed,
    Settings,
}

enum DownloadEvent {
    Status(String),
    Progress(f32),
    Finished { app_id: String, app_name: String },
    Error { app_name: String, message: String },
}

enum UiAction {
    Install(String),
    Run(String),
    Uninstall(String),
    ShowDetails(String),
}

struct VoiceAppsStore {
    settings: Settings,
    apps: Vec<AppInfo>,
    current_view: View,
    search_query: String,
    status_text: String,
    download_progress: Option<f32>,
    details_app_id: Option<String>,
    tx: Sender<DownloadEvent>,
    rx: Receiver<DownloadEvent>,
}

impl VoiceAppsStore {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_fonts_and_style(&cc.egui_ctx);

        let settings = load_settings();
        let mut apps = build_apps_data();
        for app in &mut apps {
            app.installed = check_if_installed(&settings.download_path, app.file_name);
        }

        let (tx, rx) = mpsc::channel();

        Self {
            settings,
            apps,
            current_view: View::Home,
            search_query: String::new(),
            status_text: "Готов к работе".to_string(),
            download_progress: None,
            details_app_id: None,
            tx,
            rx,
        }
    }

    fn update_apps_installation_status(&mut self) {
        for app in &mut self.apps {
            app.installed = check_if_installed(&self.settings.download_path, app.file_name);
        }
    }

    fn process_download_events(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                DownloadEvent::Status(msg) => {
                    self.status_text = msg;
                }
                DownloadEvent::Progress(p) => {
                    self.download_progress = Some(p.clamp(0.0, 1.0));
                }
                DownloadEvent::Finished { app_id, app_name } => {
                    if let Some(app) = self.apps.iter_mut().find(|a| a.id == app_id) {
                        app.installed = true;
                    }
                    self.download_progress = None;
                    self.status_text = format!("{app_name} успешно установлен!");
                    self.update_apps_installation_status();
                    show_info("Установка завершена", &format!("{app_name} успешно установлен!"));
                }
                DownloadEvent::Error { app_name, message } => {
                    self.download_progress = None;
                    self.status_text = "Ошибка установки".to_string();
                    show_error(
                        "Ошибка установки",
                        &format!("Ошибка установки {app_name}:\n{message}"),
                    );
                }
            }
        }
    }

    fn handle_action(&mut self, ctx: &egui::Context, action: UiAction) {
        match action {
            UiAction::ShowDetails(id) => {
                self.update_apps_installation_status();
                self.details_app_id = Some(id);
            }
            UiAction::Install(id) => {
                if let Some(app) = self.apps.iter().find(|a| a.id == id).cloned() {
                    self.install_app(ctx.clone(), app);
                }
            }
            UiAction::Run(id) => {
                if let Some(app) = self.apps.iter().find(|a| a.id == id).cloned() {
                    self.run_app(&app);
                }
            }
            UiAction::Uninstall(id) => {
                if let Some(app) = self.apps.iter().find(|a| a.id == id).cloned() {
                    self.uninstall_app(&app);
                }
            }
        }
    }

    fn install_app(&mut self, ctx: egui::Context, app: AppInfo) {
        self.status_text = format!("Установка {}...", app.name);
        self.download_progress = Some(0.0);

        let download_dir = PathBuf::from(&self.settings.download_path);
        if let Err(e) = fs::create_dir_all(&download_dir) {
            self.status_text = "Ошибка установки".to_string();
            self.download_progress = None;
            show_error(
                "Ошибка установки",
                &format!("Не удалось создать папку установки:\n{e}"),
            );
            return;
        }

        let file_path = download_dir.join(app.file_name);
        let tx = self.tx.clone();

        thread::spawn(move || {
            let result = download_from_gdrive(app.gdrive_id, &file_path, &tx, &ctx);
            match result {
                Ok(()) if file_path.exists() => {
                    let _ = tx.send(DownloadEvent::Finished {
                        app_id: app.id.to_string(),
                        app_name: app.name.to_string(),
                    });
                }
                Ok(()) => {
                    let _ = tx.send(DownloadEvent::Error {
                        app_name: app.name.to_string(),
                        message: "Файл не был скачан".to_string(),
                    });
                }
                Err(err) => {
                    let _ = tx.send(DownloadEvent::Error {
                        app_name: app.name.to_string(),
                        message: err,
                    });
                }
            }
            ctx.request_repaint();
        });
    }

    fn run_app(&mut self, app: &AppInfo) {
        let file_path = Path::new(&self.settings.download_path).join(app.file_name);
        if !file_path.exists() {
            self.status_text = "Ошибка запуска".to_string();
            show_error(
                "Ошибка запуска",
                &format!("Не удалось запустить {}:\nФайл приложения не найден", app.name),
            );
            return;
        }

        self.status_text = format!("Запуск {}...", app.name);
        match Command::new(&file_path).spawn() {
            Ok(_) => {
                self.status_text = format!("{} запущен", app.name);
            }
            Err(e) => {
                self.status_text = "Ошибка запуска".to_string();
                show_error(
                    "Ошибка запуска",
                    &format!("Не удалось запустить {}:\n{e}", app.name),
                );
            }
        }
    }

    fn uninstall_app(&mut self, app: &AppInfo) {
        let file_path = Path::new(&self.settings.download_path).join(app.file_name);
        if !file_path.exists() {
            self.status_text = "Ошибка удаления".to_string();
            show_error(
                "Ошибка удаления",
                &format!("Не удалось удалить {}:\nФайл приложения не найден", app.name),
            );
            return;
        }

        match fs::remove_file(&file_path) {
            Ok(_) => {
                self.update_apps_installation_status();
                self.status_text = format!("{} удален", app.name);
                show_info("Удаление завершено", &format!("{} успешно удален!", app.name));
            }
            Err(e) => {
                self.status_text = "Ошибка удаления".to_string();
                show_error(
                    "Ошибка удаления",
                    &format!("Не удалось удалить {}:\n{e}", app.name),
                );
            }
        }
    }

    fn render_header(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("header")
            .exact_height(70.0)
            .frame(egui::Frame::none().fill(BACKGROUND_MEDIUM).inner_margin(Margin::symmetric(25.0, 0.0)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new("🎙️ 99SQUAD STUDIO")
                            .color(PRIMARY_COLOR)
                            .size(22.0)
                            .strong(),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("v{LAUNCHER_VERSION}"))
                            .color(TEXT_SECONDARY)
                            .size(13.0),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if primary_button(ui, "📺 YouTube", 13.0, Vec2::new(15.0, 7.0)).clicked() {
                            let _ = open::that("https://www.youtube.com/@Ha1ne99");
                        }
                        ui.add_space(10.0);
                        if primary_button(ui, "📢 Telegram", 13.0, Vec2::new(15.0, 7.0)).clicked() {
                            let _ = open::that("https://t.me/deveddevedsquad");
                        }
                    });
                });
            });
    }

    fn render_status_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(35.0)
            .frame(egui::Frame::none().fill(BACKGROUND_MEDIUM).inner_margin(Margin::symmetric(20.0, 0.0)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new(&self.status_text)
                            .color(TEXT_SECONDARY)
                            .size(12.0),
                    );

                    if let Some(progress) = self.download_progress {
                        ui.add_space(15.0);
                        ui.add(
                            egui::ProgressBar::new(progress)
                                .desired_width(200.0)
                                .fill(PRIMARY_COLOR)
                                .show_percentage(),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("99SQUAD STUDIO Launcher {LAUNCHER_VERSION}"))
                                .color(TEXT_SECONDARY)
                                .size(12.0),
                        );
                    });
                });
            });
    }

    fn render_navigation(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("navigation")
            .exact_width(220.0)
            .resizable(false)
            .frame(egui::Frame::none().fill(BACKGROUND_MEDIUM).inner_margin(Margin::symmetric(15.0, 20.0)))
            .show(ctx, |ui| {
                ui.add_space(5.0);
                ui.label(
                    RichText::new("Навигация")
                        .color(TEXT_PRIMARY)
                        .size(17.0)
                        .strong(),
                );
                ui.add_space(22.0);

                let nav_items = [
                    ("🏠", "Главная", View::Home),
                    ("📥", "Установленные", View::Installed),
                    ("⚙️", "Настройки", View::Settings),
                ];

                for (icon, text, target) in nav_items {
                    let is_active = self.current_view == target;
                    let fill = if is_active {
                        BACKGROUND_LIGHT
                    } else {
                        BACKGROUND_MEDIUM
                    };

                    let btn = egui::Button::new(
                        RichText::new(format!(" {icon} {text}"))
                            .color(TEXT_PRIMARY)
                            .size(14.5),
                    )
                    .fill(fill)
                    .stroke(Stroke::NONE)
                    .rounding(Rounding::same(4.0))
                    .min_size(Vec2::new(ui.available_width(), 38.0));

                    if ui
                        .with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                            ui.add(btn)
                        })
                        .inner
                        .clicked()
                    {
                        self.current_view = target;
                        self.update_apps_installation_status();
                    }
                    ui.add_space(8.0);
                }
            });
    }

    fn render_home(&mut self, ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
        ui.label(
            RichText::new("99SQUAD STUDIO")
                .color(TEXT_PRIMARY)
                .size(30.0)
                .strong(),
        );
        ui.add_space(6.0);
        ui.label(
            RichText::new("Продвинутые голосовые приложения с современными технологиями")
                .color(TEXT_SECONDARY)
                .size(17.0),
        );
        ui.add_space(16.0);
        ui.label(
            RichText::new(format!(
                "🚀 Лаунчер версии {LAUNCHER_VERSION} | 🎯 4 премиальных приложения | 📥 200K+ загрузок"
            ))
            .color(PRIMARY_COLOR)
            .size(14.0)
            .strong(),
        );
        ui.add_space(20.0);

        // Поисковая строка
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("🔍 Поиск приложений:")
                    .color(TEXT_PRIMARY)
                    .size(14.0),
            );
            ui.add_space(8.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.search_query)
                    .desired_width(340.0)
                    .font(egui::FontId::proportional(14.0))
                    .margin(Margin::symmetric(8.0, 6.0)),
            );
        });
        ui.add_space(20.0);

        let query = self.search_query.to_lowercase();
        let filtered: Vec<AppInfo> = self
            .apps
            .iter()
            .filter(|app| {
                query.is_empty()
                    || app.name.to_lowercase().contains(&query)
                    || app.description.to_lowercase().contains(&query)
                    || app.category.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if filtered.is_empty() {
                    ui.add_space(90.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(
                                "😔 Приложения не найдены\n\nПопробуйте изменить поисковый запрос",
                            )
                            .color(TEXT_SECONDARY)
                            .size(18.0),
                        );
                    });
                    return;
                }

                let spacing = 20.0;
                let col_width = ((ui.available_width() - spacing) / 2.0).max(320.0);

                for row in filtered.chunks(2) {
                    ui.horizontal_top(|ui| {
                        for (idx, app) in row.iter().enumerate() {
                            if idx > 0 {
                                ui.add_space(spacing);
                            }
                            ui.allocate_ui_with_layout(
                                Vec2::new(col_width, 0.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    render_app_card(ui, app, actions);
                                },
                            );
                        }
                    });
                    ui.add_space(spacing);
                }
            });
    }

    fn render_installed(&mut self, ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
        ui.label(
            RichText::new("📥 Установленные приложения")
                .color(TEXT_PRIMARY)
                .size(25.0)
                .strong(),
        );
        ui.add_space(22.0);

        let installed: Vec<AppInfo> = self
            .apps
            .iter()
            .filter(|a| a.installed)
            .cloned()
            .collect();

        if installed.is_empty() {
            ui.add_space(90.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(
                        "📭 Установленные приложения отсутствуют\n\nПерейдите на вкладку 'Главная' чтобы установить приложения",
                    )
                    .color(TEXT_SECONDARY)
                    .size(18.0),
                );
            });
            return;
        }

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for app in &installed {
                    render_installed_app_card(ui, app, actions);
                    ui.add_space(14.0);
                }
            });
    }

    fn render_settings(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("⚙️ Настройки")
                .color(TEXT_PRIMARY)
                .size(25.0)
                .strong(),
        );
        ui.add_space(8.0);
        ui.label(
            RichText::new(format!("Версия лаунчера: {LAUNCHER_VERSION}"))
                .color(TEXT_SECONDARY)
                .size(14.0),
        );
        ui.add_space(24.0);

        ui.label(
            RichText::new("Папка для установки приложений:")
                .color(TEXT_PRIMARY)
                .size(14.0),
        );
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            let entry_width = (ui.available_width() - 120.0).max(300.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.download_path)
                    .desired_width(entry_width)
                    .font(egui::FontId::proportional(13.5))
                    .margin(Margin::symmetric(8.0, 6.0)),
            );
            ui.add_space(8.0);
            if primary_button(ui, "Обзор", 13.0, Vec2::new(15.0, 6.0)).clicked() {
                if let Some(folder) = rfd::FileDialog::new()
                    .set_directory(&self.settings.download_path)
                    .pick_folder()
                {
                    self.settings.download_path = folder.to_string_lossy().to_string();
                }
            }
        });

        ui.add_space(16.0);

        let prev_auto = self.settings.auto_update;
        ui.checkbox(
            &mut self.settings.auto_update,
            RichText::new("Автоматически проверять обновления")
                .color(TEXT_PRIMARY)
                .size(14.0),
        );
        if self.settings.auto_update != prev_auto {
            save_settings(&self.settings);
            self.update_apps_installation_status();
            show_info("Настройки", "Настройки успешно сохранены!");
        }

        ui.add_space(18.0);

        if primary_button(ui, "💾 Сохранить настройки", 14.0, Vec2::new(25.0, 10.0)).clicked() {
            save_settings(&self.settings);
            self.update_apps_installation_status();
            show_info("Настройки", "Настройки успешно сохранены!");
        }
    }

    fn render_details_modal(&mut self, ctx: &egui::Context, actions: &mut Vec<UiAction>) {
        let Some(app_id) = self.details_app_id.clone() else {
            return;
        };
        let Some(app) = self.apps.iter().find(|a| a.id == app_id).cloned() else {
            self.details_app_id = None;
            return;
        };

        // Затемнение фона под модальным окном
        let screen_rect = ctx.screen_rect();
        egui::Area::new(egui::Id::new("details_backdrop"))
            .fixed_pos(screen_rect.min)
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(screen_rect.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, Color32::from_black_alpha(170));
            });

        let mut open_window = true;
        let mut close_requested = false;

        egui::Window::new(format!("{} - Детали", app.name))
            .open(&mut open_window)
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_size(Vec2::new(880.0, 660.0))
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(BACKGROUND_DARK)
                    .stroke(Stroke::new(1.0, BACKGROUND_LIGHT))
                    .inner_margin(Margin::same(24.0)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // Заголовок
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(app.name)
                                    .color(TEXT_PRIMARY)
                                    .size(24.0)
                                    .strong(),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!("⭐ {:.1} • 📥 {}", app.rating, app.downloads))
                                        .color(TEXT_SECONDARY)
                                        .size(15.0),
                                );
                            });
                        });

                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(format!(
                                "Версия: {} • Размер: {} • Разработчик: {}\nКатегория: {} • Цена: {}",
                                app.version, app.size, app.developer, app.category, app.price
                            ))
                            .color(TEXT_SECONDARY)
                            .size(13.0),
                        );

                        ui.add_space(18.0);
                        ui.label(
                            RichText::new("📋 Описание:")
                                .color(TEXT_PRIMARY)
                                .size(15.0)
                                .strong(),
                        );
                        ui.add_space(6.0);
                        egui::Frame::none()
                            .fill(BACKGROUND_LIGHT)
                            .inner_margin(Margin::same(12.0))
                            .rounding(Rounding::same(4.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(app.description)
                                        .color(TEXT_PRIMARY)
                                        .size(13.0),
                                );
                            });

                        ui.add_space(18.0);
                        ui.label(
                            RichText::new("✨ Особенности:")
                                .color(TEXT_PRIMARY)
                                .size(15.0)
                                .strong(),
                        );
                        ui.add_space(6.0);
                        for feature in &app.features {
                            ui.label(
                                RichText::new(format!("• {feature}"))
                                    .color(TEXT_SECONDARY)
                                    .size(13.0),
                            );
                        }

                        ui.add_space(18.0);
                        ui.label(
                            RichText::new("⚙️ Системные требования:")
                                .color(TEXT_PRIMARY)
                                .size(15.0)
                                .strong(),
                        );
                        ui.add_space(6.0);
                        for req in &app.requirements {
                            ui.label(
                                RichText::new(format!("• {req}"))
                                    .color(TEXT_SECONDARY)
                                    .size(13.0),
                            );
                        }

                        ui.add_space(24.0);
                        ui.horizontal(|ui| {
                            if app.installed {
                                if primary_button(
                                    ui,
                                    "▶ Запустить приложение",
                                    14.0,
                                    Vec2::new(22.0, 10.0),
                                )
                                .clicked()
                                {
                                    actions.push(UiAction::Run(app.id.to_string()));
                                    close_requested = true;
                                }
                                ui.add_space(10.0);
                                if secondary_button(
                                    ui,
                                    "🗑 Удалить приложение",
                                    14.0,
                                    Vec2::new(22.0, 10.0),
                                )
                                .clicked()
                                {
                                    actions.push(UiAction::Uninstall(app.id.to_string()));
                                    close_requested = true;
                                }
                            } else if primary_button(
                                ui,
                                "📥 Установить приложение",
                                14.0,
                                Vec2::new(22.0, 10.0),
                            )
                            .clicked()
                            {
                                actions.push(UiAction::Install(app.id.to_string()));
                                close_requested = true;
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if secondary_button(ui, "✕ Закрыть", 14.0, Vec2::new(22.0, 10.0))
                                    .clicked()
                                {
                                    close_requested = true;
                                }
                            });
                        });
                    });
            });

        if !open_window || close_requested {
            self.details_app_id = None;
        }
    }
}

impl eframe::App for VoiceAppsStore {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_download_events();

        self.render_header(ctx);
        self.render_status_bar(ctx);
        self.render_navigation(ctx);

        let mut actions = Vec::new();

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BACKGROUND_DARK).inner_margin(Margin::same(25.0)))
            .show(ctx, |ui| match self.current_view {
                View::Home => self.render_home(ui, &mut actions),
                View::Installed => self.render_installed(ui, &mut actions),
                View::Settings => self.render_settings(ui),
            });

        self.render_details_modal(ctx, &mut actions);

        for action in actions {
            self.handle_action(ctx, action);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        save_settings(&self.settings);
    }
}

fn render_app_card(ui: &mut egui::Ui, app: &AppInfo, actions: &mut Vec<UiAction>) {
    egui::Frame::none()
        .fill(CARD_COLOR)
        .inner_margin(Margin::same(20.0))
        .rounding(Rounding::same(4.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // Заголовок и рейтинг
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(app.name)
                        .color(TEXT_PRIMARY)
                        .size(20.0)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("⭐ {:.1}", app.rating))
                            .color(TEXT_PRIMARY)
                            .size(13.0),
                    );
                });
            });

            ui.add_space(12.0);

            // Краткое описание (первый абзац до \n\n)
            let short_desc = app.description.split("\n\n").next().unwrap_or(app.description);
            egui::Frame::none()
                .fill(BACKGROUND_LIGHT)
                .inner_margin(Margin::symmetric(10.0, 8.0))
                .rounding(Rounding::same(3.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(64.0);
                    ui.label(RichText::new(short_desc).color(TEXT_PRIMARY).size(12.5));
                });

            ui.add_space(12.0);

            // Информация
            ui.label(
                RichText::new(format!(
                    "📦 {} • 🏷️ v{} • 👤 {}",
                    app.size, app.version, app.developer
                ))
                .color(TEXT_SECONDARY)
                .size(12.0),
            );

            ui.add_space(14.0);

            // Кнопки действий
            ui.horizontal(|ui| {
                if app.installed {
                    if primary_button(ui, "▶ Запустить", 13.0, Vec2::new(18.0, 8.0)).clicked() {
                        actions.push(UiAction::Run(app.id.to_string()));
                    }
                    ui.add_space(8.0);
                    if secondary_button(ui, "🗑 Удалить", 13.0, Vec2::new(18.0, 8.0)).clicked() {
                        actions.push(UiAction::Uninstall(app.id.to_string()));
                    }
                } else if primary_button(ui, "📥 Установить", 13.0, Vec2::new(18.0, 8.0)).clicked() {
                    actions.push(UiAction::Install(app.id.to_string()));
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if secondary_button(ui, "📖 Подробнее", 13.0, Vec2::new(14.0, 8.0)).clicked() {
                        actions.push(UiAction::ShowDetails(app.id.to_string()));
                    }
                });
            });
        });
}

fn render_installed_app_card(ui: &mut egui::Ui, app: &AppInfo, actions: &mut Vec<UiAction>) {
    egui::Frame::none()
        .fill(CARD_COLOR)
        .inner_margin(Margin::symmetric(20.0, 15.0))
        .rounding(Rounding::same(4.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(app.name)
                        .color(TEXT_PRIMARY)
                        .size(18.0)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("v{}", app.version))
                            .color(TEXT_SECONDARY)
                            .size(13.0),
                    );
                });
            });

            ui.add_space(8.0);
            ui.label(
                RichText::new(format!(
                    "📦 {} • 👤 {} • 🏷️ {}",
                    app.size, app.developer, app.category
                ))
                .color(TEXT_SECONDARY)
                .size(12.0),
            );

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if primary_button(ui, "▶ Запустить", 13.0, Vec2::new(18.0, 6.0)).clicked() {
                    actions.push(UiAction::Run(app.id.to_string()));
                }
                ui.add_space(8.0);
                if secondary_button(ui, "🗑 Удалить", 13.0, Vec2::new(18.0, 6.0)).clicked() {
                    actions.push(UiAction::Uninstall(app.id.to_string()));
                }
                ui.add_space(8.0);
                if secondary_button(ui, "📖 Подробнее", 13.0, Vec2::new(14.0, 6.0)).clicked() {
                    actions.push(UiAction::ShowDetails(app.id.to_string()));
                }
            });
        });
}

fn primary_button(ui: &mut egui::Ui, label: &str, font_size: f32, pad: Vec2) -> egui::Response {
    let text = RichText::new(label)
        .color(Color32::BLACK)
        .size(font_size)
        .strong();
    let btn = egui::Button::new(text)
        .fill(PRIMARY_COLOR)
        .stroke(Stroke::NONE)
        .rounding(Rounding::same(3.0));
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = pad;
        ui.add(btn)
    })
    .inner
}

fn secondary_button(ui: &mut egui::Ui, label: &str, font_size: f32, pad: Vec2) -> egui::Response {
    let text = RichText::new(label).color(TEXT_PRIMARY).size(font_size);
    let btn = egui::Button::new(text)
        .fill(BACKGROUND_LIGHT)
        .stroke(Stroke::NONE)
        .rounding(Rounding::same(3.0));
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = pad;
        ui.add(btn)
    })
    .inner
}

fn download_from_gdrive(
    file_id: &str,
    dest_path: &Path,
    tx: &Sender<DownloadEvent>,
    ctx: &egui::Context,
) -> Result<(), String> {
    let client = reqwest::blocking::Client::builder()
        .cookie_store(true)
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
        .build()
        .map_err(|e| format!("Не удалось создать HTTP-клиент: {e}"))?;

    // Прямой эндпоинт Google Drive с подтверждением загрузки крупных файлов
    let url = format!(
        "https://drive.usercontent.google.com/download?id={file_id}&export=download&confirm=t"
    );

    let mut response = client
        .get(&url)
        .send()
        .map_err(|e| format!("Ошибка соединения с Google Drive: {e}"))?;

    if !response.status().is_success() {
        return Err(format!("Сервер вернул статус {}", response.status()));
    }

    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    if content_type.contains("text/html") {
        return Err("Google Drive вернул HTML-страницу вместо файла (возможно, превышена квота или файл недоступен)".to_string());
    }

    let total_size = response.content_length();
    let mut file =
        File::create(dest_path).map_err(|e| format!("Не удалось создать файл: {e}"))?;

    let mut downloaded: u64 = 0;
    let mut buffer = [0u8; 65536];

    loop {
        let bytes_read = response
            .read(&mut buffer)
            .map_err(|e| format!("Ошибка чтения потока: {e}"))?;
        if bytes_read == 0 {
            break;
        }
        file.write_all(&buffer[..bytes_read])
            .map_err(|e| format!("Ошибка записи на диск: {e}"))?;
        downloaded += bytes_read as u64;

        if let Some(total) = total_size {
            if total > 0 {
                let progress = downloaded as f32 / total as f32;
                let _ = tx.send(DownloadEvent::Progress(progress));
                ctx.request_repaint();
            }
        } else {
            let mb = downloaded as f64 / (1024.0 * 1024.0);
            let _ = tx.send(DownloadEvent::Status(format!("Загрузка... {mb:.1} MB")));
            ctx.request_repaint();
        }
    }

    Ok(())
}

fn configure_fonts_and_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    // Подгружаем Segoe UI и Segoe UI Emoji на Windows для точного совпадения со шрифтом оригинала
    if let Ok(bytes) = fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts
            .font_data
            .insert("segoe_ui".to_owned(), egui::FontData::from_owned(bytes));
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe_ui".to_owned());
    }
    if let Ok(bytes) = fs::read(r"C:\Windows\Fonts\seguiemj.ttf") {
        fonts
            .font_data
            .insert("segoe_emoji".to_owned(), egui::FontData::from_owned(bytes));
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .push("segoe_emoji".to_owned());
    }

    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BACKGROUND_DARK;
    visuals.window_fill = BACKGROUND_DARK;
    visuals.extreme_bg_color = BACKGROUND_LIGHT;
    visuals.widgets.noninteractive.bg_fill = BACKGROUND_MEDIUM;
    visuals.widgets.inactive.bg_fill = BACKGROUND_LIGHT;
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x36, 0x36, 0x36);
    visuals.widgets.active.bg_fill = PRIMARY_COLOR;
    visuals.selection.bg_fill = PRIMARY_COLOR;
    visuals.selection.stroke = Stroke::new(1.0, Color32::BLACK);
    ctx.set_visuals(visuals);
}

fn load_settings() -> Settings {
    let path = Path::new(SETTINGS_FILE);
    if path.exists() {
        if let Ok(content) = fs::read_to_string(path) {
            if let Ok(saved) = serde_json::from_str::<Settings>(&content) {
                return saved;
            }
        }
    }
    Settings::default()
}

fn save_settings(settings: &Settings) {
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let _ = fs::write(SETTINGS_FILE, json);
    }
}

fn check_if_installed(download_path: &str, file_name: &str) -> bool {
    Path::new(download_path).join(file_name).exists()
}

fn show_info(title: &str, message: &str) {
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(message)
        .set_level(rfd::MessageLevel::Info)
        .show();
}

fn show_error(title: &str, message: &str) {
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(message)
        .set_level(rfd::MessageLevel::Error)
        .show();
}

fn build_apps_data() -> Vec<AppInfo> {
    vec![
        AppInfo {
            id: "auto_clicker",
            name: "🖱️ Авто Кликер",
            version: "1.2.0",
            description: "Автоматический кликер для профессионального использования. \
Мощный инструмент для автоматизации любых задач, требующих повторяющихся кликов. \
Идеальное решение для геймеров, тестировщиков программного обеспечения и всех, \
кто хочет оптимизировать свою работу за компьютером.\n\n\
Основные возможности:\n\
• Интеллектуальное распознавание элементов интерфейса\n\
• Запись и воспроизведение сложных сценариев кликов\n\
• Работа в фоновом режиме без вмешательства в пользовательский опыт\n\
• Поддержка всех популярных игр и приложений",
            category: "Автоматизация",
            rating: 4.8,
            downloads: "28K+",
            size: "68 MB",
            developer: "99SQUAD STUDIO",
            price: "Бесплатно",
            features: vec![
                "Умное позиционирование - автоматическое определение координат",
                "Гибкие интервалы - от миллисекунд до нескольких часов",
                "Горячие клавиши - мгновенный запуск/остановка",
                "Несколько режимов - одиночные, множественные, циклические клики",
                "Сохранение профилей - быстрая загрузка настроек",
                "Совместимость - работает с любыми приложениями и играми",
                "Простой интерфейс - интуитивно понятное управление",
                "Оптимизация - минимальное потребление ресурсов",
            ],
            requirements: vec![
                "Windows 10/11 (x64)",
                "2GB RAM",
                "DirectX 11",
                "50MB свободного места",
            ],
            file_name: "auto_clicker.exe",
            gdrive_url: "https://drive.google.com/file/d/12sdKr3gYontrw9uPpp1EBlhXi2OiuiMw/view?usp=sharing",
            gdrive_id: "12sdKr3gYontrw9uPpp1EBlhXi2OiuiMw",
            installed: false,
        },
        AppInfo {
            id: "voice_typing",
            name: "🎤 Голосовой Ввод",
            version: "2.1.0",
            description: "Инновационная система голосового ввода с передовыми технологиями. \
Революционное приложение для преобразования речи в текст с использованием \
современных нейросетевых технологий. Распознает русскую речь с высокой \
точностью и автоматически форматирует текст согласно правилам грамматики.\n\n\
Ключевые преимущества:\n\
• Точность распознавания 98.7% для русского языка\n\
• Автоматическая пунктуация и капитализация\n\
• Поддержка специализированной лексики\n\
• Работа в режиме реального времени",
            category: "Голосовой ввод",
            rating: 4.9,
            downloads: "45K+",
            size: "156 MB",
            developer: "99SQUAD STUDIO",
            price: "Бесплатно",
            features: vec![
                "Современная обработка - передовые технологии распознавания",
                "Высокая точность - 98.7% для русской речи",
                "Автопунктуация - умная расстановка знаков препинания",
                "Шумоподавление - четкое распознавание в любых условиях",
                "Форматирование - автоматическое оформление текста",
                "Голосовые команды - управление приложением голосом",
                "Словари - поддержка технических и специализированных терминов",
                "Мультиязычность - базовое распознавание английской речи",
                "Быстрый отклик - минимальная задержка при обработке",
            ],
            requirements: vec![
                "Windows 10/11 (x64)",
                "Микрофон",
                "4GB RAM",
                "1GB свободного места",
                "Интернет-соединение",
            ],
            file_name: "voice_typing.exe",
            gdrive_url: "https://drive.google.com/file/d/1WV33LsPVQ6LhqVLRVvuHmb2OiKns2_Sm/view?usp=sharing",
            gdrive_id: "1WV33LsPVQ6LhqVLRVvuHmb2OiKns2_Sm",
            installed: false,
        },
        AppInfo {
            id: "sergey_assistant",
            name: "⚡ Помощник Сергей",
            version: "3.5.0",
            description: "Умный голосовой помощник с расширенными возможностями. \
Мощный голосовой ассистент, который превратит ваш компьютер в интеллектуальную \
рабочую станцию. Управляйте играми, приложениями и системными функциями с помощью \
простых голосовых команд на естественном языке.\n\n\
Особенности системы:\n\
• Интеграция с 150+ популярными играми и приложениями\n\
• Контекстное понимание команд и запросов\n\
• Автоматизация рутинных системных задач\n\
• Расширенная поддержка мультимедиа",
            category: "Голосовые помощники",
            rating: 4.9,
            downloads: "67K+",
            size: "245 MB",
            developer: "99SQUAD STUDIO",
            price: "Бесплатно",
            features: vec![
                "Игровая интеграция - управление 150+ играми",
                "Системные команды - полный контроль над ПК",
                "Умный поиск - быстрый доступ к информации",
                "Медиауправление - контроль музыки и видео",
                "Планировщик - автоматизация задач по расписанию",
                "Веб-навигация - голосовой поиск в интернете",
                "Уведомления - голосовые оповещения о событиях",
                "Контекстное понимание - запоминание предыдущих команд",
                "Кастомизация - настройка под ваши потребности",
            ],
            requirements: vec![
                "Windows 10/11 (x64)",
                "Микрофон",
                "8GB RAM",
                "2GB свободного места",
                "Стабильный интернет",
            ],
            file_name: "sergey_assistant.exe",
            gdrive_url: "https://drive.google.com/file/d/1TRPQD4QbWOMMRHNTmQ0XsH0fjzhXV4_q/view?usp=sharing",
            gdrive_id: "1TRPQD4QbWOMMRHNTmQ0XsH0fjzhXV4_q",
            installed: false,
        },
        AppInfo {
            id: "dexter_assistant",
            name: "🎤 Помощник Декстер",
            version: "4.2.0",
            description: "Мощнейший голосовой помощник для профессионального использования. \
Флагманский продукт 99SQUAD STUDIO - продвинутая система голосового управления \
с глубокой интеграцией современных технологий. Предназначен для пользователей, которые \
требуют максимальной производительности и автоматизации от своего компьютера.\n\n\
Премиум-функционал:\n\
• Управление 500+ приложениями и играми\n\
• Интеграция с IoT устройствами умного дома\n\
• Продвинутое понимание контекста\n\
• Профессиональные инструменты автоматизации",
            category: "Голосовые помощники",
            rating: 5.0,
            downloads: "89K+",
            size: "512 MB",
            developer: "99SQUAD STUDIO",
            price: "Бесплатно",
            features: vec![
                "Продвинутые технологии - глубокое машинное обучение",
                "Умный дом - интеграция с IoT устройствами",
                "Расширенная игровая поддержка - 500+ приложений",
                "Профессиональные сценарии - автоматизация рабочих процессов",
                "Мультиязычность - поддержка 5 языков",
                "Аналитика - детальная статистика использования",
                "Безопасность - локальная обработка конфиденциальных данных",
                "Максимальная производительность - оптимизация для мощных ПК",
                "Расширенное управление - сложные голосовые команды",
                "Самообучение - адаптация под стиль пользователя",
            ],
            requirements: vec![
                "Windows 10/11 (x64)",
                "Микрофон",
                "16GB RAM",
                "SSD рекомендовано",
                "5GB свободного места",
                "Высокоскоростной интернет",
            ],
            file_name: "dexter_assistant.exe",
            gdrive_url: "https://drive.google.com/file/d/16-0LyTf16pogLb3AP7c_c9TIYa7Mmh4y/view?usp=sharing",
            gdrive_id: "16-0LyTf16pogLb3AP7c_c9TIYa7Mmh4y",
            installed: false,
        },
    ]
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("99SQUAD STUDIO")
            .with_inner_size([1400.0, 800.0])
            .with_min_inner_size([1200.0, 700.0]),
        ..Default::default()
    };

    eframe::run_native(
        "99SQUAD STUDIO",
        options,
        Box::new(|cc| Ok(Box::new(VoiceAppsStore::new(cc)))),
    )
}