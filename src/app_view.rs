use gpui::{
    actions, div, img, linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px, rgb,
    rgba, App, AppContext, Context, Entity, FontWeight, IntoElement, Menu, MenuItem, ParentElement,
    PathPromptOptions, SharedString, Styled, Window, WindowBackgroundAppearance, WindowOptions,
};
use gpui_component::{
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    input::{Input, InputState},
    menu::AppMenuBar,
    notification::Notification,
    progress::Progress,
    scroll::ScrollableElement,
    theme::Theme,
    Disableable, IconName, Root, Sizable as _, StyledExt, TitleBar,
};
use regex::Regex;
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use url::Url;

use crate::{
    api::VideoParseClient,
    downloader::{spawn_download, DownloadEvent, DownloadHandle},
    history_db::{
        clear_downloads, delete_download, load_downloads, upsert_download, PersistedDownload,
    },
    models::ApiResponse,
    settings::AppSettings,
    wx_backend,
};

actions!(
    videounbox,
    [
        QuitApp,
        FocusUrlInput,
        OpenSettings,
        ClearResult,
        SubmitParse,
        ShowMainWindow,
        OpenDownloadFolder
    ]
);

#[derive(Clone, Debug)]
pub enum ParseState {
    Idle,
    Loading,
    Success(ApiResponse),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppPage {
    Home,
    Settings,
    Channels,
}

static PENDING_PAGE: OnceLock<Mutex<Option<AppPage>>> = OnceLock::new();

fn pending_page_store() -> &'static Mutex<Option<AppPage>> {
    PENDING_PAGE.get_or_init(|| Mutex::new(None))
}

#[derive(Clone, Debug)]
struct DownloadRecord {
    id: u64,
    label: String,
    file_name: String,
    url: String,
    target_path: PathBuf,
    decrypt_key: Option<u64>,
    enc_len: u32,
    state: DownloadState,
    last_persisted_bytes: u64,
}

#[derive(Clone, Debug)]
enum DownloadState {
    Queued,
    Downloading {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Paused {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Completed {
        total_bytes: Option<u64>,
    },
    Failed(String),
}

pub struct VideoParserView {
    pub url_input: Entity<InputState>,
    pub key_input: Entity<InputState>,
    pub path_input: Entity<InputState>,
    pub menu_bar: Entity<AppMenuBar>,
    pub parse_state: ParseState,
    pub settings: AppSettings,
    pub api_client: VideoParseClient,
    pub page: AppPage,
    downloads: Vec<DownloadRecord>,
    next_download_id: u64,
    active_downloads: Vec<(u64, DownloadHandle)>,
    url_regex: Regex,
}

// ---------- Theme tokens ----------
const ACCENT: u32 = 0x7ce2ff;
const ACCENT_2: u32 = 0xa580ff;
const TEXT_PRIMARY: u32 = 0xfafcff;
const TEXT_MUTED: u32 = 0xf7fbfff0;
const TEXT_FAINT: u32 = 0xecf3ffd2;
const SURFACE_BORDER: u32 = 0xffffff30;
const SURFACE_BORDER_SOFT: u32 = 0xffffff1f;
const CARD_BG_TOP: u32 = 0xffffff12;
const CARD_BG_BOTTOM: u32 = 0xffffff05;
const PANEL_BG: u32 = 0xffffff0c;

impl VideoParserView {
    fn ellipsize_text(text: &str, max_chars: usize) -> String {
        let char_count = text.chars().count();
        if char_count <= max_chars {
            return text.to_string();
        }
        let mut out = String::with_capacity(max_chars + 1);
        out.extend(text.chars().take(max_chars.saturating_sub(1)));
        out.push('…');
        out
    }

    fn with_loaded_download_ids(mut self) -> Self {
        self.next_download_id = self.downloads.iter().map(|item| item.id).max().unwrap_or(0) + 1;
        self
    }

    fn load_download_history() -> Vec<DownloadRecord> {
        load_downloads()
            .unwrap_or_default()
            .into_iter()
            .map(Self::from_persisted_download)
            .collect()
    }

    fn from_persisted_download(item: PersistedDownload) -> DownloadRecord {
        let state = match item.state.as_str() {
            "downloading" => DownloadState::Paused {
                downloaded_bytes: item.downloaded_bytes,
                total_bytes: item.total_bytes,
            },
            "paused" => DownloadState::Paused {
                downloaded_bytes: item.downloaded_bytes,
                total_bytes: item.total_bytes,
            },
            "completed" => DownloadState::Completed {
                total_bytes: item.total_bytes,
            },
            "failed" => {
                DownloadState::Failed(item.error_message.unwrap_or_else(|| "下载失败".to_string()))
            }
            _ => DownloadState::Queued,
        };

        DownloadRecord {
            id: item.id,
            label: item.label,
            file_name: item.file_name,
            url: item.url,
            target_path: PathBuf::from(item.target_path),
            decrypt_key: None,
            enc_len: 131072,
            state,
            last_persisted_bytes: item.downloaded_bytes,
        }
    }

    fn to_persisted_download(item: &DownloadRecord) -> PersistedDownload {
        let (state, downloaded_bytes, total_bytes, error_message) = match &item.state {
            DownloadState::Queued => ("queued".to_string(), 0, None, None),
            DownloadState::Downloading {
                downloaded_bytes,
                total_bytes,
            } => (
                "downloading".to_string(),
                *downloaded_bytes,
                *total_bytes,
                None,
            ),
            DownloadState::Paused {
                downloaded_bytes,
                total_bytes,
            } => ("paused".to_string(), *downloaded_bytes, *total_bytes, None),
            DownloadState::Completed { total_bytes } => (
                "completed".to_string(),
                item.last_persisted_bytes,
                *total_bytes,
                None,
            ),
            DownloadState::Failed(error) => (
                "failed".to_string(),
                item.last_persisted_bytes,
                None,
                Some(error.clone()),
            ),
        };

        PersistedDownload {
            id: item.id,
            label: item.label.clone(),
            file_name: item.file_name.clone(),
            url: item.url.clone(),
            target_path: item.target_path.to_string_lossy().to_string(),
            state,
            downloaded_bytes,
            total_bytes,
            error_message,
            _updated_at: 0,
        }
    }

    fn persist_download_record(item: &DownloadRecord) {
        let _ = upsert_download(&Self::to_persisted_download(item));
    }

    fn persist_download_by_id(&self, id: u64) {
        if let Some(item) = self.downloads.iter().find(|item| item.id == id) {
            Self::persist_download_record(item);
        }
    }

    fn target_path_for_file(&self, file_name: &str) -> PathBuf {
        PathBuf::from(self.settings.effective_download_path()).join(file_name)
    }

    fn find_download_by_path(&self, target_path: &Path) -> Option<&DownloadRecord> {
        self.downloads
            .iter()
            .find(|item| item.target_path.as_path() == target_path)
    }

    fn find_active_download_id_by_path(&self, target_path: &Path) -> Option<u64> {
        self.find_download_by_path(target_path).and_then(|record| {
            self.active_downloads
                .iter()
                .find(|(id, _)| *id == record.id)
                .map(|(id, _)| *id)
        })
    }

    pub fn new_with_page(page: AppPage, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = AppSettings::load();
        let default_path = settings.effective_download_path();
        let api_key_value = settings.api_key.clone();
        let url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("粘贴 TikTok / 抖音 / 小红书 / Instagram 等分享链接…")
                .clean_on_escape()
        });
        let key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入你的 API Key（可选）")
                .clean_on_escape()
        });
        let path_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(default_path.clone())
                .clean_on_escape()
        });
        key_input.update(cx, |input, cx| input.set_value(api_key_value, window, cx));
        path_input.update(cx, |input, cx| input.set_value(default_path, window, cx));

        let menu_bar = AppMenuBar::new(cx);

        Self {
            url_input,
            key_input,
            path_input,
            menu_bar,
            parse_state: ParseState::Idle,
            settings,
            api_client: VideoParseClient::default(),
            page,
            downloads: Self::load_download_history(),
            next_download_id: 1,
            active_downloads: Vec::new(),
            url_regex: Regex::new(r#"https?://[^\s"'<>]+"#).expect("url regex should compile"),
        }
        .with_loaded_download_ids()
    }

    pub fn init_app(window: &mut Window, cx: &mut App) {
        cx.activate(true);
        cx.on_action(Self::quit_app);
        cx.on_action(Self::show_main_window_action);
        cx.on_action(Self::open_download_folder_action);
        cx.on_action(Self::open_settings_action);
        cx.on_action(Self::clear_result_action);
        cx.on_action(|_: &FocusUrlInput, _cx: &mut App| {});
        cx.on_action(|_: &SubmitParse, _cx: &mut App| {});

        if !cfg!(target_os = "windows") {
            cx.set_menus([
                Menu::new("VideoUnbox").items([
                    MenuItem::action("打开主窗口", ShowMainWindow),
                    MenuItem::action("打开下载目录", OpenDownloadFolder),
                    MenuItem::separator(),
                    MenuItem::action("Settings", OpenSettings),
                    MenuItem::separator(),
                    MenuItem::action("Quit", QuitApp),
                ]),
                Menu::new("文件").items([
                    MenuItem::action("打开主窗口", ShowMainWindow),
                    MenuItem::action("打开下载目录", OpenDownloadFolder),
                    MenuItem::separator(),
                    MenuItem::action("设置", OpenSettings),
                ]),
                Menu::new("Edit").items([
                    MenuItem::action("Focus URL Input", FocusUrlInput),
                    MenuItem::action("Clear Result", ClearResult),
                ]),
            ]);

            cx.set_dock_menu(vec![
                MenuItem::action("打开主窗口", ShowMainWindow),
                MenuItem::action("打开下载目录", OpenDownloadFolder),
                MenuItem::separator(),
                MenuItem::action("退出", QuitApp),
            ]);
        }

        let _ = window;
    }

    fn quit_app(_: &QuitApp, cx: &mut App) {
        cx.quit();
    }

    fn show_main_window_action(_: &ShowMainWindow, cx: &mut App) {
        if !focus_existing_window_for_page(AppPage::Home, cx) {
            open_main_window(cx);
        }
    }

    fn open_download_folder_action(_: &OpenDownloadFolder, cx: &mut App) {
        let path = AppSettings::load().effective_download_path();
        let _ = std::fs::create_dir_all(&path);
        if let Ok(url) = Url::from_directory_path(&path) {
            cx.open_url(url.as_str());
        } else {
            cx.open_url(&path);
        }
    }

    fn open_settings_action(_: &OpenSettings, cx: &mut App) {
        if !focus_existing_window_for_page(AppPage::Settings, cx) {
            open_settings_window(cx);
        }
    }
    fn clear_result_action(_: &ClearResult, _cx: &mut App) {}

    fn normalize_url(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        if let Some(m) = self.url_regex.find(trimmed) {
            m.as_str()
                .trim_matches(|c: char| c == ')' || c == ']' || c == '}' || c == ',' || c == ';')
                .to_string()
        } else {
            trimmed.to_string()
        }
    }

    fn extract_url_from_text(&self, raw: &str) -> Option<String> {
        let normalized = self.normalize_url(raw);
        if normalized.starts_with("http://") || normalized.starts_with("https://") {
            Some(normalized)
        } else {
            None
        }
    }

    fn push_error_toast(
        message: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = message.into();
        Root::update(window, cx, |root, window, cx| {
            root.notification.update(cx, |list, cx| {
                list.push(Notification::error(message.clone()), window, cx);
            });
        });
    }

    fn push_success_toast(
        message: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = message.into();
        Root::update(window, cx, |root, window, cx| {
            root.notification.update(cx, |list, cx| {
                list.push(Notification::success(message.clone()), window, cx);
            });
        });
    }

    fn sanitize_filename(&self, raw: &str) -> String {
        let mut name = raw
            .chars()
            .map(|ch| match ch {
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
                c if c.is_control() => '_',
                c => c,
            })
            .collect::<String>()
            .trim()
            .to_string();

        if name.is_empty() {
            name = "videounbox".to_string();
        }

        if name.chars().count() > 80 {
            name = name.chars().take(80).collect();
        }
        name
    }

    fn format_bytes(&self, bytes: u64) -> String {
        const KB: f64 = 1024.0;
        const MB: f64 = KB * 1024.0;
        const GB: f64 = MB * 1024.0;
        let value = bytes as f64;
        if value >= GB {
            format!("{:.2} GB", value / GB)
        } else if value >= MB {
            format!("{:.1} MB", value / MB)
        } else if value >= KB {
            format!("{:.1} KB", value / KB)
        } else {
            format!("{bytes} B")
        }
    }

    fn open_local_path(path: &PathBuf, cx: &mut App) {
        if let Ok(url) = Url::from_file_path(path) {
            cx.open_url(url.as_str());
        } else {
            cx.open_url(&path.to_string_lossy());
        }
    }

    fn find_download_mut(&mut self, id: u64) -> Option<&mut DownloadRecord> {
        self.downloads.iter_mut().find(|item| item.id == id)
    }

    fn stop_tracking_download(&mut self, id: u64) {
        self.active_downloads
            .retain(|(active_id, _)| *active_id != id);
    }

    fn remove_download_record(&mut self, id: u64) {
        if let Some((_, handle)) = self
            .active_downloads
            .iter()
            .find(|(active_id, _)| *active_id == id)
        {
            handle.cancel();
        }
        self.stop_tracking_download(id);
        self.downloads.retain(|item| item.id != id);
        let _ = delete_download(id);
    }

    fn clear_download_records(&mut self) {
        for (_, handle) in &self.active_downloads {
            handle.cancel();
        }
        self.active_downloads.clear();
        self.downloads.clear();
        let _ = clear_downloads();
    }

    fn start_download_job(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(record) = self.downloads.iter().find(|item| item.id == id).cloned() else {
            return;
        };

        self.stop_tracking_download(id);
        let (handle, rx) = spawn_download(id, record.url.clone(), record.target_path.clone(), 5);
        self.active_downloads.push((id, handle));
        let decrypt_key = record.decrypt_key;
        let enc_len = record.enc_len;

        let weak = cx.entity().downgrade();
        let window_handle = window.window_handle();
        window
            .spawn(cx, async move |cx| {
                loop {
                    let event = match rx.try_recv() {
                        Ok(event) => event,
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(40))
                                .await;
                            continue;
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
                    };

                    let is_terminal = matches!(
                        event,
                        DownloadEvent::Paused { .. }
                            | DownloadEvent::Completed { .. }
                            | DownloadEvent::Failed { .. }
                    );

                    let _ = window_handle.update(cx, |_, window, cx| {
                        let _ = weak.update(cx, |view, cx| {
                            match event.clone() {
                                DownloadEvent::Started { id, total_bytes } => {
                                    if let Some(item) = view.find_download_mut(id) {
                                        item.state = DownloadState::Downloading {
                                            downloaded_bytes: item.last_persisted_bytes,
                                            total_bytes,
                                        };
                                    }
                                    view.persist_download_by_id(id);
                                }
                                DownloadEvent::Progress {
                                    id,
                                    downloaded_bytes,
                                    total_bytes,
                                } => {
                                    let mut should_persist = false;
                                    if let Some(item) = view.find_download_mut(id) {
                                        item.state = DownloadState::Downloading {
                                            downloaded_bytes,
                                            total_bytes,
                                        };
                                        if downloaded_bytes
                                            .saturating_sub(item.last_persisted_bytes)
                                            >= 512 * 1024
                                        {
                                            item.last_persisted_bytes = downloaded_bytes;
                                            should_persist = true;
                                        }
                                    }
                                    if should_persist {
                                        view.persist_download_by_id(id);
                                    }
                                }
                                DownloadEvent::Paused {
                                    id,
                                    downloaded_bytes,
                                    total_bytes,
                                } => {
                                    view.stop_tracking_download(id);
                                    if let Some(item) = view.find_download_mut(id) {
                                        item.last_persisted_bytes = downloaded_bytes;
                                        item.state = DownloadState::Paused {
                                            downloaded_bytes,
                                            total_bytes,
                                        };
                                    }
                                    view.persist_download_by_id(id);
                                    Self::push_error_toast("下载已暂停，可稍后继续", window, cx);
                                }
                                DownloadEvent::Completed {
                                    id,
                                    path,
                                    total_bytes,
                                } => {
                                    let decrypt_result = decrypt_key.map(|key| {
                                        wx_backend::decrypt_download_file(&path, key, enc_len)
                                    });
                                    view.stop_tracking_download(id);
                                    if let Some(item) = view.find_download_mut(id) {
                                        item.target_path = path.clone();
                                        item.last_persisted_bytes = std::fs::metadata(&path)
                                            .map(|meta| meta.len())
                                            .ok()
                                            .or(total_bytes)
                                            .unwrap_or(item.last_persisted_bytes);
                                        match decrypt_result {
                                            Some(Ok(())) | None => {
                                                item.state =
                                                    DownloadState::Completed { total_bytes };
                                            }
                                            Some(Err(ref err)) => {
                                                item.state = DownloadState::Failed(err.to_string());
                                            }
                                        }
                                    }
                                    view.persist_download_by_id(id);
                                    match decrypt_result {
                                        Some(Ok(())) => Self::push_success_toast(
                                            "下载完成，已按视频号 key 自动解密",
                                            window,
                                            cx,
                                        ),
                                        Some(Err(err)) => {
                                            Self::push_error_toast(
                                                format!("下载完成，但解密失败：{err}"),
                                                window,
                                                cx,
                                            );
                                        }
                                        None => Self::push_success_toast(
                                            "下载完成，可直接打开文件",
                                            window,
                                            cx,
                                        ),
                                    }
                                }
                                DownloadEvent::Failed { id, error } => {
                                    view.stop_tracking_download(id);
                                    if let Some(item) = view.find_download_mut(id) {
                                        item.state = DownloadState::Failed(error.clone());
                                    }
                                    view.persist_download_by_id(id);
                                    Self::push_error_toast(error, window, cx);
                                }
                            }
                            cx.notify();
                        });
                    });

                    if is_terminal {
                        break;
                    }
                }
                Ok::<(), anyhow::Error>(())
            })
            .detach();
    }

    fn queue_download_with_options(
        &mut self,
        label: String,
        file_name: String,
        url: String,
        decrypt_key: Option<u64>,
        enc_len: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_dir = PathBuf::from(self.settings.effective_download_path());
        let target_path = target_dir.join(file_name.clone());

        if let Some(existing) = self
            .downloads
            .iter()
            .find(|item| item.url == url && item.target_path == target_path)
            .map(|item| item.id)
        {
            self.start_download_job(existing, window, cx);
            Self::push_success_toast("继续现有下载任务", window, cx);
            return;
        }

        let id = self.next_download_id;
        self.next_download_id += 1;
        self.downloads.insert(
            0,
            DownloadRecord {
                id,
                label,
                file_name,
                url,
                target_path,
                decrypt_key,
                enc_len,
                state: DownloadState::Queued,
                last_persisted_bytes: 0,
            },
        );
        self.persist_download_by_id(id);
        self.start_download_job(id, window, cx);
        Self::push_success_toast("已加入下载队列（最多 5 路分段）", window, cx);
        cx.notify();
    }

    // ---------- Actions ----------

    fn on_parse_click(
        &mut self,
        _event: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.parse_state, ParseState::Loading) {
            return;
        }

        let raw = self.url_input.read(cx).value().to_string();
        let normalized = match self.extract_url_from_text(&raw) {
            Some(url) => url,
            None if raw.trim().is_empty() => {
                Self::push_error_toast("请先粘贴可解析的视频链接或分享文案", window, cx);
                self.parse_state = ParseState::Error("请输入 URL 或分享文案".to_string());
                cx.notify();
                return;
            }
            None => {
                Self::push_error_toast("未识别到可解析链接，请检查分享文案", window, cx);
                self.parse_state = ParseState::Error("没有识别到 http/https 链接".to_string());
                cx.notify();
                return;
            }
        };

        if normalized.is_empty() {
            Self::push_error_toast("请先粘贴可解析的视频链接", window, cx);
            self.parse_state = ParseState::Error("请输入 URL".to_string());
            cx.notify();
            return;
        }

        self.url_input.update(cx, |input, cx| {
            input.set_value(normalized.clone(), window, cx)
        });

        self.parse_state = ParseState::Loading;
        self.url_input
            .update(cx, |input, cx| input.set_loading(true, window, cx));
        cx.notify();

        let client = self.api_client.clone();
        let key = self.settings.api_key();
        let request_task =
            cx.background_spawn(async move { client.parse_video(&normalized, key.as_deref()) });

        cx.spawn_in(window, async move |this, cx| {
            let result = request_task.await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.url_input
                    .update(cx, |input, cx| input.set_loading(false, window, cx));

                match result {
                    Ok(payload) => {
                        if payload.indicates_login() {
                            let message = payload.message_text();
                            view.parse_state = ParseState::Error(message.clone());
                            if let Some(url) = payload.login_url.clone() {
                                cx.open_url(&url);
                                Self::push_error_toast(
                                    format!("接口提示需要登录，已尝试打开登录页：{url}"),
                                    window,
                                    cx,
                                );
                            } else {
                                Self::push_error_toast(
                                    format!("接口提示需要登录：{message}"),
                                    window,
                                    cx,
                                );
                            }
                        } else {
                            view.parse_state = ParseState::Success(payload);
                            Self::push_success_toast("解析成功，下载地址已就绪", window, cx);
                        }
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        view.parse_state = ParseState::Error(msg.clone());
                        Self::push_error_toast(msg, window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_settings(&mut self, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Pre-fill key input with current saved value.
        let key_value = self.settings.api_key.clone();
        self.key_input
            .update(cx, |input, cx| input.set_value(key_value, window, cx));
        let path_value = self.settings.download_path.clone();
        self.path_input
            .update(cx, |input, cx| input.set_value(path_value, window, cx));
        self.page = AppPage::Settings;
        cx.notify();
    }

    fn on_choose_download_path(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        let window_handle = window.window_handle();
        let path_receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择下载目录".into()),
        });

        window
            .spawn(cx, async move |cx| {
                let path = match path_receiver.await {
                    Ok(Ok(Some(mut paths))) => paths.pop(),
                    _ => None,
                };

                if let Some(path) = path {
                    let path_str = path.to_string_lossy().to_string();
                    let _ = window_handle.update(cx, |_, window, cx| {
                        let _ = this.update(cx, |view, cx| {
                            view.path_input.update(cx, |input, cx| {
                                input.set_value(path_str.clone(), window, cx)
                            });
                            view.settings.set_download_path(path_str.clone());
                            Self::push_success_toast("下载路径已选择并保存", window, cx);
                            cx.notify();
                        });
                    });
                }

                Ok::<(), anyhow::Error>(())
            })
            .detach();
    }

    fn close_settings(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.page = AppPage::Home;
        cx.notify();
    }

    fn open_channels_page(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.page = AppPage::Channels;
        cx.notify();
    }

    fn close_channels_page(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.page = AppPage::Settings;
        cx.notify();
    }

    fn on_save_key(&mut self, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.key_input.read(cx).value().to_string();
        let had_key = !self.settings.api_key.is_empty();
        self.settings.set_api_key(value);
        let now_has_key = !self.settings.api_key.is_empty();
        let msg = match (had_key, now_has_key) {
            (_, true) => "API Key 已保存",
            (true, false) => "API Key 已清除",
            _ => "未输入 API Key",
        };
        Self::push_success_toast(msg, window, cx);
        cx.notify();
    }

    fn on_save_path(&mut self, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.path_input.read(cx).value().to_string();
        self.settings.set_download_path(value);
        Self::push_success_toast(
            format!(
                "下载路径已更新：{}",
                self.settings.effective_download_path()
            ),
            window,
            cx,
        );
        cx.notify();
    }

    fn on_open_apizero(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.open_url("https://www.apizero.cn/");
    }

    fn on_open_download_path(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = self.settings.effective_download_path();
        // Ensure folder exists, then open in the system file manager.
        let _ = std::fs::create_dir_all(&path);
        if let Ok(url) = Url::from_directory_path(&path) {
            cx.open_url(url.as_str());
        } else {
            cx.open_url(&path);
        }
    }

    fn on_start_wx_backend(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        wx_backend::set_verbose_logging(self.settings.wx_verbose_logs);
        let download_path = self.settings.effective_download_path();
        Self::push_success_toast("正在启动微信视频号后端…", window, cx);
        let task = cx.background_spawn(async move { wx_backend::start(&download_path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |_view, window, cx| {
                match result {
                    Ok(()) => Self::push_success_toast("微信视频号后端已启动", window, cx),
                    Err(err) => Self::push_error_toast(err.to_string(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn on_stop_wx_backend(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        Self::push_success_toast("正在停止微信视频号后端…", window, cx);
        let task = cx.background_spawn(async move { wx_backend::stop() });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |_view, window, cx| {
                match result {
                    Ok(()) => Self::push_success_toast("微信视频号后端已停止", window, cx),
                    Err(err) => Self::push_error_toast(err.to_string(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn on_open_wx_backend_dir(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = wx_backend::runtime_dir();
        let _ = std::fs::create_dir_all(&path);
        if let Ok(url) = Url::from_directory_path(&path) {
            cx.open_url(url.as_str());
        } else {
            cx.open_url(&path.to_string_lossy());
        }
    }

    fn on_open_wx_backend_config(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = wx_backend::config_path();
        if !path.exists() {
            let _ = wx_backend::ensure_config(&self.settings.effective_download_path());
        }
        if let Ok(url) = Url::from_file_path(&path) {
            cx.open_url(url.as_str());
        } else {
            cx.open_url(&path.to_string_lossy());
        }
    }

    fn on_open_wx_backend_logs(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = wx_backend::bootstrap_log_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if !path.exists() {
            let _ = std::fs::write(&path, "");
        }
        if let Ok(url) = Url::from_file_path(&path) {
            cx.open_url(url.as_str());
        } else {
            cx.open_url(&path.to_string_lossy());
        }
    }

    fn on_open_wx_api(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.open_url("http://127.0.0.1:2022/api/status");
    }

    fn on_open_wx_cert(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = wx_backend::ca_cert_path();
        if let Ok(url) = Url::from_file_path(&path) {
            cx.open_url(url.as_str());
        }
    }

    fn on_download_wx_cert(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.open_url("http://127.0.0.1:2022/api/proxy/cert");
    }

    #[cfg(target_os = "windows")]
    fn on_install_wx_cert(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        Self::push_success_toast("正在请求管理员权限安装证书…", window, cx);
        let task = cx.background_spawn(async move { wx_backend::install_ca_cert_windows() });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |_view, window, cx| {
                match result {
                    Ok(()) => Self::push_success_toast("根证书安装成功！", window, cx),
                    Err(err) => Self::push_error_toast(err.to_string(), window, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    #[cfg(not(target_os = "windows"))]
    fn on_install_wx_cert(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        Self::push_error_toast("当前平台不支持一键安装 Windows 证书", window, cx);
        cx.notify();
    }

    fn on_toggle_wx_verbose_logs(
        &mut self,
        _: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let enabled = !self.settings.wx_verbose_logs;
        self.settings.set_wx_verbose_logs(enabled);
        wx_backend::set_verbose_logging(enabled);
        Self::push_success_toast(
            if enabled {
                "详细日志已开启"
            } else {
                "详细日志已关闭"
            },
            window,
            cx,
        );
        cx.notify();
    }

    fn on_open_wx_capture_api(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.open_url("http://127.0.0.1:2022/api/channels/capture/list?limit=50");
    }

    // ---------- Reusable bits ----------

    fn icon_chip(&self, icon: IconName, tint: u32) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_center()
            .size_8()
            .rounded_lg()
            .bg(rgba((tint << 8) | 0x22))
            .border_1()
            .border_color(rgba((tint << 8) | 0x44))
            .text_color(rgb(tint))
            .child(icon)
    }

    fn pill(&self, label: SharedString, tint: u32) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_full()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .bg(rgba((tint << 8) | 0x1f))
            .border_1()
            .border_color(rgba((tint << 8) | 0x55))
            .text_color(rgb(tint))
            .child(label)
    }

    fn glass_card(&self) -> gpui::Div {
        div()
            .rounded_3xl()
            .bg(linear_gradient(
                135.,
                linear_color_stop(rgba(CARD_BG_TOP), 0.),
                linear_color_stop(rgba(CARD_BG_BOTTOM), 1.),
            ))
            .border_1()
            .border_color(rgba(SURFACE_BORDER))
            .shadow_lg()
    }

    fn soft_panel(&self) -> gpui::Div {
        div()
            .rounded_2xl()
            .bg(rgba(PANEL_BG))
            .border_1()
            .border_color(rgba(SURFACE_BORDER_SOFT))
    }

    fn frosted_overlay(&self) -> impl IntoElement {
        div()
            .absolute()
            .inset_0()
            .bg(linear_gradient(
                160.,
                linear_color_stop(rgba(0x0a122070), 0.),
                linear_color_stop(rgba(0x1a113060), 1.),
            ))
            .child(
                div()
                    .absolute()
                    .top(px(-160.))
                    .left(px(-120.))
                    .size(px(420.))
                    .rounded_full()
                    .bg(rgba(0x8fe8ff18)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(180.))
                    .right(px(-180.))
                    .size(px(480.))
                    .rounded_full()
                    .bg(rgba(0xa580ff16)),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(-120.))
                    .left(px(120.))
                    .size(px(380.))
                    .rounded_full()
                    .bg(rgba(0xffffff0b)),
            )
    }

    fn media_thumb(
        &self,
        url: Option<String>,
        fallback_icon: IconName,
        tint: u32,
    ) -> impl IntoElement {
        url.map(|url| {
            img(url)
                .size(px(52.))
                .rounded_xl()
                .border_1()
                .border_color(rgba(SURFACE_BORDER))
                .into_any_element()
        })
        .unwrap_or_else(|| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(52.))
                .rounded_xl()
                .bg(linear_gradient(
                    140.,
                    linear_color_stop(rgba((tint << 8) | 0x46), 0.),
                    linear_color_stop(rgba(0xffffff10), 1.),
                ))
                .border_1()
                .border_color(rgba(SURFACE_BORDER))
                .text_color(rgb(tint))
                .child(fallback_icon)
                .into_any_element()
        })
    }

    fn brand_logo(&self) -> impl IntoElement {
        div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(px(84.))
            .rounded_full()
            .bg(linear_gradient(
                145.,
                linear_color_stop(rgba(0x8fe8ff66), 0.),
                linear_color_stop(rgba(0xa580ff22), 1.),
            ))
            .border_1()
            .border_color(rgba(0xffffff26))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(62.))
                    .rounded_full()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(rgb(0x0d1324), 0.),
                        linear_color_stop(rgb(0x151126), 1.),
                    ))
                    .border_1()
                    .border_color(rgba(0xffffff14))
                    .child(
                        div()
                            .text_size(px(22.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("VU"),
                    ),
            )
    }

    fn section_header(
        &self,
        icon: IconName,
        tint: u32,
        title: impl Into<SharedString>,
        subtitle: Option<SharedString>,
    ) -> impl IntoElement {
        let title = title.into();
        let subtitle_el = subtitle.map(|s| div().text_xs().text_color(rgba(TEXT_MUTED)).child(s));

        div()
            .flex()
            .items_center()
            .gap_3()
            .child(self.icon_chip(icon, tint))
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xeaf0ff))
                            .child(title),
                    )
                    .when_some(subtitle_el, |this, el| this.child(el)),
            )
    }

    fn info_row(
        &self,
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> impl IntoElement {
        div()
            .v_flex()
            .items_start()
            .gap_1()
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(rgba(0xffffff08))
            .border_1()
            .border_color(rgba(SURFACE_BORDER_SOFT))
            .child(
                div()
                    .text_xs()
                    .text_color(rgba(TEXT_MUTED))
                    .child(label.into()),
            )
            .child(
                div()
                    .w_full()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(TEXT_PRIMARY))
                    .line_height(px(20.))
                    .child(value.into()),
            )
    }

    fn info_row_compact(
        &self,
        label: impl Into<SharedString>,
        full_value: impl Into<String>,
        max_chars: usize,
    ) -> impl IntoElement {
        let full_value = full_value.into();
        let compact = self.compact_path(&full_value, max_chars);
        self.info_row(label, compact)
    }

    fn kv_pill(
        &self,
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(rgba(0xffffff08))
            .border_1()
            .border_color(rgba(SURFACE_BORDER_SOFT))
            .child(
                div()
                    .text_xs()
                    .text_color(rgba(TEXT_MUTED))
                    .child(label.into()),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(value.into()),
            )
    }

    fn control_row(
        &self,
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
        hint: impl Into<SharedString>,
        action: impl IntoElement,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py_3()
            .rounded_lg()
            .bg(rgba(0xffffff08))
            .border_1()
            .border_color(rgba(SURFACE_BORDER_SOFT))
            .child(
                div()
                    .flex_1()
                    .min_w(px(260.))
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(label.into()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgba(TEXT_MUTED))
                                    .child(value.into()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(px(18.))
                            .text_color(rgba(TEXT_FAINT))
                            .child(hint.into()),
                    ),
            )
            .child(action)
    }

    fn compact_path(&self, path: impl AsRef<str>, max_chars: usize) -> String {
        let path = path.as_ref();
        let chars = path.chars().count();
        if chars <= max_chars {
            return path.to_string();
        }
        let keep = max_chars.saturating_sub(1) / 2;
        let start: String = path.chars().take(keep).collect();
        let end: String = path
            .chars()
            .rev()
            .take(keep)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("{start}…{end}")
    }

    fn render_download_record(
        &self,
        item: &DownloadRecord,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (status_text, status_tint) = match &item.state {
            DownloadState::Queued => ("排队中".to_string(), ACCENT_2),
            DownloadState::Downloading {
                downloaded_bytes,
                total_bytes,
            } => match total_bytes {
                Some(total) => (
                    format!(
                        "下载中 · {} / {}",
                        self.format_bytes(*downloaded_bytes),
                        self.format_bytes(*total)
                    ),
                    ACCENT,
                ),
                None => (
                    format!("下载中 · {}", self.format_bytes(*downloaded_bytes)),
                    ACCENT,
                ),
            },
            DownloadState::Paused {
                downloaded_bytes,
                total_bytes,
            } => match total_bytes {
                Some(total) => (
                    format!(
                        "已暂停 · {} / {}",
                        self.format_bytes(*downloaded_bytes),
                        self.format_bytes(*total)
                    ),
                    0xffb86b,
                ),
                None => (
                    format!("已暂停 · {}", self.format_bytes(*downloaded_bytes)),
                    0xffb86b,
                ),
            },
            DownloadState::Completed { total_bytes } => (
                total_bytes
                    .map(|total| format!("已完成 · {}", self.format_bytes(total)))
                    .unwrap_or_else(|| "已完成".to_string()),
                0x6ef0a8,
            ),
            DownloadState::Failed(err) => (format!("失败 · {err}"), 0xff7b8b),
        };

        let id = item.id;
        let path = item.target_path.clone();
        let can_resume = matches!(
            item.state,
            DownloadState::Paused { .. } | DownloadState::Failed(_)
        );
        let is_downloading = matches!(
            item.state,
            DownloadState::Downloading { .. } | DownloadState::Queued
        );
        let can_open = matches!(item.state, DownloadState::Completed { .. });

        let resume = cx.processor(|view, id: u64, window, cx| {
            view.start_download_job(id, window, cx);
        });
        let cancel = cx.processor(|view, id: u64, _window, cx| {
            if let Some((_, handle)) = view
                .active_downloads
                .iter()
                .find(|(active_id, _)| *active_id == id)
            {
                handle.cancel();
            }
            if let Some(item) = view.find_download_mut(id) {
                if let DownloadState::Downloading {
                    downloaded_bytes,
                    total_bytes,
                } = item.state.clone()
                {
                    item.state = DownloadState::Paused {
                        downloaded_bytes,
                        total_bytes,
                    };
                }
            }
            view.persist_download_by_id(id);
            cx.notify();
        });
        let remove = cx.processor(|view, id: u64, _window, cx| {
            view.remove_download_record(id);
            cx.notify();
        });

        self.soft_panel()
            .v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(item.label.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgba(TEXT_MUTED))
                                    .child(item.file_name.clone()),
                            ),
                    )
                    .child(self.pill(status_text.into(), status_tint)),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new(format!("history-open-{}", item.id))
                            .ghost()
                            .icon(IconName::ExternalLink)
                            .label("打开文件")
                            .disabled(!can_open)
                            .on_click(move |_, _, cx| Self::open_local_path(&path, cx)),
                    )
                    .child(
                        Button::new(format!("history-open-dir-{}", item.id))
                            .ghost()
                            .icon(IconName::FolderOpen)
                            .label("打开目录")
                            .on_click({
                                let path = item.target_path.clone();
                                move |_, _, cx| {
                                    let folder = path
                                        .parent()
                                        .map(|p| p.to_path_buf())
                                        .unwrap_or(path.clone());
                                    Self::open_local_path(&folder, cx);
                                }
                            }),
                    )
                    .child(
                        Button::new(format!("history-resume-{}", item.id))
                            .primary()
                            .icon(IconName::Play)
                            .label("继续")
                            .disabled(!can_resume)
                            .on_click(move |_, window, cx| {
                                resume(id, window, cx);
                            }),
                    )
                    .child(
                        Button::new(format!("history-cancel-{}", item.id))
                            .ghost()
                            .icon(IconName::Close)
                            .label("暂停")
                            .disabled(!is_downloading)
                            .on_click(move |_, window, cx| {
                                cancel(id, window, cx);
                            }),
                    )
                    .child(
                        Button::new(format!("history-delete-{}", item.id))
                            .ghost()
                            .icon(IconName::CircleX)
                            .label("删除")
                            .on_click(move |_, window, cx| {
                                remove(id, window, cx);
                            }),
                    ),
            )
    }

    fn render_download_history(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let clear_all = cx.processor(|view, _: (), _window, cx| {
            view.clear_download_records();
            cx.notify();
        });
        let content = if self.downloads.is_empty() {
            div()
                .text_sm()
                .text_color(rgba(TEXT_MUTED))
                .child("还没有下载记录。解析成功后，选择你要的视频/音频/封面开始下载。")
                .into_any_element()
        } else {
            self.downloads
                .iter()
                .take(6)
                .fold(div().v_flex().gap_3(), |container, item| {
                    container.child(self.render_download_record(item, cx))
                })
                .into_any_element()
        };

        self.glass_card()
            .v_flex()
            .gap_4()
            .p_5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(self.section_header(
                        IconName::LayoutDashboard,
                        ACCENT_2,
                        "下载历史",
                        Some("支持单个删除、全部清空、继续与打开文件".into()),
                    ))
                    .child(
                        Button::new("history-clear-all")
                            .ghost()
                            .icon(IconName::CircleX)
                            .label("一键清空")
                            .disabled(self.downloads.is_empty())
                            .on_click(move |_, window, cx| {
                                clear_all((), window, cx);
                            }),
                    ),
            )
            .child(content)
    }

    fn asset_progress_meta(
        &self,
        target_path: &Path,
    ) -> Option<(f32, SharedString, bool, Option<u64>)> {
        let record = self.find_download_by_path(target_path)?;
        match &record.state {
            DownloadState::Queued => {
                Some((0.0, "已加入队列，等待开始…".into(), true, Some(record.id)))
            }
            DownloadState::Downloading {
                downloaded_bytes,
                total_bytes,
            } => {
                let percent = total_bytes
                    .map(|total| {
                        if total == 0 {
                            0.0
                        } else {
                            (*downloaded_bytes as f32 / total as f32) * 100.0
                        }
                    })
                    .unwrap_or(8.0)
                    .clamp(0.0, 100.0);
                let text: SharedString = match total_bytes {
                    Some(total) => format!(
                        "正在下载 · {} / {}",
                        self.format_bytes(*downloaded_bytes),
                        self.format_bytes(*total)
                    )
                    .into(),
                    None => format!("正在下载 · {}", self.format_bytes(*downloaded_bytes)).into(),
                };
                Some((percent, text, false, Some(record.id)))
            }
            DownloadState::Paused {
                downloaded_bytes,
                total_bytes,
            } => {
                let percent = total_bytes
                    .map(|total| {
                        if total == 0 {
                            0.0
                        } else {
                            (*downloaded_bytes as f32 / total as f32) * 100.0
                        }
                    })
                    .unwrap_or(0.0)
                    .clamp(0.0, 100.0);
                let text: SharedString = match total_bytes {
                    Some(total) => format!(
                        "已暂停 · {} / {}",
                        self.format_bytes(*downloaded_bytes),
                        self.format_bytes(*total)
                    )
                    .into(),
                    None => format!("已暂停 · {}", self.format_bytes(*downloaded_bytes)).into(),
                };
                Some((percent, text, false, Some(record.id)))
            }
            DownloadState::Failed(error) => Some((
                0.0,
                format!("下载失败 · {error}").into(),
                false,
                Some(record.id),
            )),
            DownloadState::Completed { total_bytes } => Some((
                100.0,
                total_bytes
                    .map(|bytes| format!("目录中已存在 · {}", self.format_bytes(bytes)))
                    .unwrap_or_else(|| "目录中已存在".to_string())
                    .into(),
                false,
                Some(record.id),
            )),
        }
    }

    fn render_media_asset_row(
        &self,
        cx: &mut Context<Self>,
        id: String,
        name: String,
        subtitle: String,
        format_label: &'static str,
        size_label: String,
        url: Option<String>,
        file_name: String,
        decrypt_key: Option<u64>,
        enc_len: u32,
        thumb_url: Option<String>,
        icon: IconName,
        tint: u32,
    ) -> impl IntoElement {
        let queue = cx.processor(
            |view, payload: (String, String, String, Option<u64>, u32), window, cx| {
                view.queue_download_with_options(
                    payload.0.clone(),
                    payload.1.clone(),
                    payload.2.clone(),
                    payload.3,
                    payload.4,
                    window,
                    cx,
                );
            },
        );
        let cancel = cx.processor(|view, id: u64, _window, cx| {
            if let Some((_, handle)) = view
                .active_downloads
                .iter()
                .find(|(active_id, _)| *active_id == id)
            {
                handle.cancel();
            }
            if let Some(item) = view.find_download_mut(id) {
                if let DownloadState::Downloading {
                    downloaded_bytes,
                    total_bytes,
                } = item.state.clone()
                {
                    item.state = DownloadState::Paused {
                        downloaded_bytes,
                        total_bytes,
                    };
                }
            }
            view.persist_download_by_id(id);
            cx.notify();
        });

        let target_path = self.target_path_for_file(&file_name);
        let file_exists = target_path.exists();
        let record = self.find_download_by_path(&target_path);
        let has_url = url.is_some();
        let progress_meta = self.asset_progress_meta(&target_path);
        let is_downloading = matches!(
            record.map(|r| &r.state),
            Some(DownloadState::Queued | DownloadState::Downloading { .. })
        );
        let can_resume = matches!(
            record.map(|r| &r.state),
            Some(DownloadState::Paused { .. } | DownloadState::Failed(_))
        ) && !file_exists;
        let primary_label = if file_exists {
            "已下载"
        } else if is_downloading {
            "下载中"
        } else if can_resume {
            "继续下载"
        } else {
            "下载"
        };
        let primary_icon = if file_exists {
            IconName::Check
        } else if can_resume {
            IconName::Play
        } else {
            IconName::ArrowDown
        };

        self.soft_panel()
            .v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(self.media_thumb(thumb_url, icon, tint))
                            .child(
                                div()
                                    .v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .child(name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgba(TEXT_MUTED))
                                            .child(subtitle),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgba(TEXT_FAINT))
                                            .child(format!("{format_label} · {size_label}")),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(self.pill(format_label.into(), tint))
                            .child(
                                Button::new(id)
                                    .primary()
                                    .icon(primary_icon)
                                    .label(primary_label)
                                    .disabled(file_exists || is_downloading || !has_url)
                                    .on_click({
                                        let url = url.clone();
                                        let file_name = file_name.clone();
                                        let label = name.clone();
                                        move |_, window, cx| {
                                            let Some(url) = url.clone() else {
                                                return;
                                            };
                                            queue(
                                                (
                                                    label.clone(),
                                                    file_name.clone(),
                                                    url,
                                                    decrypt_key,
                                                    enc_len,
                                                ),
                                                window,
                                                cx,
                                            );
                                        }
                                    }),
                            )
                            .when(is_downloading, |this| {
                                let active_id = self.find_active_download_id_by_path(&target_path);
                                this.child(
                                    Button::new(format!("pause-{}", file_name))
                                        .ghost()
                                        .icon(IconName::Pause)
                                        .label("暂停")
                                        .disabled(active_id.is_none())
                                        .on_click(move |_, window, cx| {
                                            if let Some(id) = active_id {
                                                cancel(id, window, cx);
                                            }
                                        }),
                                )
                            }),
                    ),
            )
            .when_some(progress_meta, |this, (percent, text, loading, _)| {
                this.child(
                    div()
                        .v_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .child(div().text_xs().text_color(rgba(TEXT_MUTED)).child(text))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgba(TEXT_FAINT))
                                        .child(format!("{percent:.0}%")),
                                ),
                        )
                        .child(
                            Progress::new(format!("asset-progress-{}", file_name))
                                .w_full()
                                .h_2()
                                .loading(loading)
                                .value(percent)
                                .color(rgb(tint)),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Clipboard::new(format!("copy-asset-{format_label}-{size_label}"))
                            .value(url.clone().unwrap_or_default())
                            .tooltip("复制下载链接"),
                    )
                    .child(
                        Button::new(format!("open-asset-{format_label}-{size_label}"))
                            .ghost()
                            .icon(IconName::ExternalLink)
                            .label("打开链接")
                            .disabled(url.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(url) = &url {
                                    cx.open_url(url);
                                }
                            }),
                    ),
            )
    }

    fn render_compact_download_row(
        &self,
        cx: &mut Context<Self>,
        id: String,
        name: String,
        subtitle: String,
        format_label: &'static str,
        size_label: String,
        url: Option<String>,
        file_name: String,
        decrypt_key: Option<u64>,
        enc_len: u32,
        tint: u32,
    ) -> impl IntoElement {
        let queue = cx.processor(
            |view, payload: (String, String, String, Option<u64>, u32), window, cx| {
                view.queue_download_with_options(
                    payload.0.clone(),
                    payload.1.clone(),
                    payload.2.clone(),
                    payload.3,
                    payload.4,
                    window,
                    cx,
                );
            },
        );
        let cancel = cx.processor(|view, id: u64, _window, cx| {
            if let Some((_, handle)) = view
                .active_downloads
                .iter()
                .find(|(active_id, _)| *active_id == id)
            {
                handle.cancel();
            }
            if let Some(item) = view.find_download_mut(id) {
                if let DownloadState::Downloading {
                    downloaded_bytes,
                    total_bytes,
                } = item.state.clone()
                {
                    item.state = DownloadState::Paused {
                        downloaded_bytes,
                        total_bytes,
                    };
                }
            }
            view.persist_download_by_id(id);
            cx.notify();
        });

        let target_path = self.target_path_for_file(&file_name);
        let file_exists = target_path.exists();
        let record = self.find_download_by_path(&target_path);
        let has_url = url.is_some();
        let is_downloading = matches!(
            record.map(|r| &r.state),
            Some(DownloadState::Queued | DownloadState::Downloading { .. })
        );
        let can_resume = matches!(
            record.map(|r| &r.state),
            Some(DownloadState::Paused { .. } | DownloadState::Failed(_))
        ) && !file_exists;
        let primary_label = if file_exists {
            "已下载"
        } else if is_downloading {
            "下载中"
        } else if can_resume {
            "继续"
        } else {
            "下载"
        };
        let primary_icon = if file_exists {
            IconName::Check
        } else if can_resume {
            IconName::Play
        } else {
            IconName::ArrowDown
        };

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py_3()
            .rounded_lg()
            .bg(rgba(0xffffff08))
            .border_1()
            .border_color(rgba(SURFACE_BORDER_SOFT))
            .child(
                div()
                    .flex_1()
                    .min_w(px(240.))
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(Self::ellipsize_text(&name, 34)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgba(TEXT_MUTED))
                            .child(Self::ellipsize_text(&subtitle, 48)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgba(TEXT_FAINT))
                            .child(format!("{format_label} · {size_label}")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(self.pill(format_label.into(), tint))
                    .child(
                        Button::new(id)
                            .primary()
                            .icon(primary_icon)
                            .label(primary_label)
                            .disabled(file_exists || is_downloading || !has_url)
                            .on_click({
                                let url = url.clone();
                                let file_name = file_name.clone();
                                let label = name.clone();
                                move |_, window, cx| {
                                    let Some(url) = url.clone() else {
                                        return;
                                    };
                                    queue(
                                        (
                                            label.clone(),
                                            file_name.clone(),
                                            url,
                                            decrypt_key,
                                            enc_len,
                                        ),
                                        window,
                                        cx,
                                    );
                                }
                            }),
                    )
                    .when(is_downloading, |this| {
                        let active_id = self.find_active_download_id_by_path(&target_path);
                        this.child(
                            Button::new(format!("pause-compact-{}", file_name))
                                .ghost()
                                .icon(IconName::Pause)
                                .label("暂停")
                                .disabled(active_id.is_none())
                                .on_click(move |_, window, cx| {
                                    if let Some(id) = active_id {
                                        cancel(id, window, cx);
                                    }
                                }),
                        )
                    }),
            )
    }

    fn render_result_card(
        &self,
        response: &ApiResponse,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let data = response
            .data
            .as_ref()
            .expect("success state must contain data");
        let title = data.title.clone().unwrap_or_else(|| "未命名视频".into());
        let cover_url = data.cover_url.clone();
        let video_url = data.video_url.clone();
        let audio_url = data.audio_url.clone();
        let stats = response.stats.clone();

        let platform = response
            .platform
            .clone()
            .unwrap_or_else(|| "unknown".into());
        let media_type = response.media_type.clone().unwrap_or_else(|| "未知".into());
        let title_safe = self.sanitize_filename(&title);
        let main_video_name = format!("{title_safe}.mp4");
        let audio_name = format!("{title_safe}.mp3");
        let cover_name = format!("{title_safe}.jpg");
        let author_name = stats
            .as_ref()
            .and_then(|s| s.author_name.clone())
            .unwrap_or_else(|| "未知作者".into());
        let author_avatar = stats.as_ref().and_then(|s| s.author_avatar.clone());
        let cover_or_avatar = cover_url.clone().or(author_avatar.clone());
        let play_count = stats
            .as_ref()
            .and_then(|s| s.play_count)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-".into());
        let like_count = stats
            .as_ref()
            .and_then(|s| s.like_count)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-".into());
        let comment_count = stats
            .as_ref()
            .and_then(|s| s.comment_count)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-".into());
        let share_count = stats
            .as_ref()
            .and_then(|s| s.share_count)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-".into());
        let collect_count = stats
            .as_ref()
            .and_then(|s| s.collect_count)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-".into());
        let publish_time = stats
            .as_ref()
            .and_then(|s| s.publish_time.clone())
            .unwrap_or_else(|| "-".into());

        let variants = if response.video_list.is_empty() {
            div()
                .text_sm()
                .text_color(rgba(TEXT_MUTED))
                .child("接口未返回多码率视频列表")
                .into_any_element()
        } else {
            response
                .video_list
                .iter()
                .enumerate()
                .fold(div().v_flex().gap_3(), |container, (idx, item)| {
                    let size = item.size.clone().unwrap_or_else(|| "--".into());
                    let quality = item.quality.clone().unwrap_or_else(|| "unknown".into());
                    let resolution = item.resolution.clone().unwrap_or_else(|| "?x?".into());
                    let url = item.url.clone();
                    let file_name = format!(
                        "{title_safe}-{}-{}.mp4",
                        quality,
                        resolution.replace('x', "_")
                    );
                    container.child(self.render_media_asset_row(
                        cx,
                        format!("variant-download-{idx}"),
                        format!("#{} {}", idx + 1, quality),
                        format!("清晰度 {resolution}"),
                        "MP4",
                        size,
                        Some(url),
                        file_name,
                        None,
                        131072,
                        cover_or_avatar.clone(),
                        IconName::Play,
                        ACCENT,
                    ))
                })
                .into_any_element()
        };

        self.glass_card()
            .v_flex()
            .gap_5()
            .p_6()
            .child(
                div()
                    .v_flex()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(self.pill(platform.into(), ACCENT))
                            .child(self.pill(media_type.into(), ACCENT_2)),
                    )
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(0xf7fbff))
                            .child(title),
                    ),
            )
            .child(
                self.soft_panel()
                    .v_flex()
                    .gap_4()
                    .p_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                author_avatar
                                    .clone()
                                    .map(|url| {
                                        img(url)
                                            .size(px(56.))
                                            .rounded_full()
                                            .border_1()
                                            .border_color(rgba(SURFACE_BORDER))
                                            .into_any_element()
                                    })
                                    .unwrap_or_else(|| self.hero_icon(IconName::User, ACCENT_2).into_any_element()),
                            )
                            .child(
                                div()
                                    .v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .child(author_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgba(TEXT_MUTED))
                                            .child(format!("发布时间 · {publish_time}")),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .grid()
                            .gap_2()
                            .child(self.info_row("播放", play_count))
                            .child(self.info_row("点赞", like_count))
                            .child(self.info_row("评论", comment_count)),
                    )
                    .child(
                        div()
                            .grid()
                            .gap_2()
                            .child(self.info_row("分享", share_count))
                            .child(self.info_row("收藏", collect_count)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgba(TEXT_FAINT))
                    .child("解析成功后，先选你要下载的资源，再用内建下载器执行：支持 5 路并发分段、取消、继续、历史记录。"),
            )
            .child(
                div()
                    .v_flex()
                    .gap_3()
                    .child(self.section_header(
                        IconName::ArrowDown,
                        ACCENT,
                        "视频资源",
                        Some("主视频与多码率视频分开列出，直接选择下载".into()),
                    ))
                    .child(
                        div()
                            .v_flex()
                            .gap_3()
                            .child(self.render_media_asset_row(
                                cx,
                                "download-main-video".into(),
                                "无水印主视频".into(),
                                format!("作者 · {author_name}"),
                                "MP4",
                                "主资源".into(),
                                video_url.clone(),
                                main_video_name,
                                None,
                                131072,
                                cover_or_avatar.clone(),
                                IconName::Play,
                                ACCENT,
                            ))
                            .child(variants),
                    ),
            )
            .child(
                div()
                    .v_flex()
                    .gap_3()
                    .child(self.section_header(
                        IconName::Bell,
                        0xffb86b,
                        "音频与封面",
                        Some("音频和封面独立成组，避免和视频下载混在一起".into()),
                    ))
                    .child(
                        div()
                            .v_flex()
                            .gap_3()
                            .child(self.render_media_asset_row(
                                cx,
                                "download-main-audio".into(),
                                "独立音频".into(),
                                format!("作者 · {author_name}"),
                                "MP3",
                                "音频流".into(),
                                audio_url.clone(),
                                audio_name,
                                None,
                                131072,
                                cover_or_avatar.clone(),
                                IconName::Bell,
                                0xffb86b,
                            ))
                            .child(self.render_media_asset_row(
                                cx,
                                "download-main-cover".into(),
                                "封面图".into(),
                                format!("发布于 {publish_time}"),
                                "JPG",
                                "封面".into(),
                                cover_url.clone(),
                                cover_name,
                                None,
                                131072,
                                cover_url.clone(),
                                IconName::Frame,
                                ACCENT_2,
                            )),
                    ),
            )
            .child(self.render_download_history(cx))
    }

    fn render_wx_channels_result(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let captures = wx_backend::list_channels_captures(60);
        let feed_captures = captures
            .iter()
            .filter(|item| item.kind == "feed_profile" || item.kind == "live_profile")
            .collect::<Vec<_>>();
        if feed_captures.is_empty() {
            return None;
        }

        let list = feed_captures.into_iter().enumerate().fold(
            div().v_flex().gap_4(),
            |container, (capture_idx, capture)| {
                let Some(feed) = capture.data.get("feed") else {
                    return container;
                };
                let assets = wx_backend::channel_download_assets(capture);
                if assets.is_empty() {
                    return container;
                }
                let title = feed
                    .get("title")
                    .and_then(|v| v.as_str())
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or("视频号内容");
                let contact = feed.get("contact");
                let author_name = contact
                    .and_then(|v| v.get("nickname"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("未知作者");
                let avatar_url = contact
                    .and_then(|v| v.get("avatar_url"))
                    .and_then(|v| v.as_str())
                    .map(|v| v.to_string());
                let cover_url = feed
                    .get("cover_url")
                    .and_then(|v| v.as_str())
                    .filter(|v| !v.is_empty())
                    .map(|v| v.to_string());
                let kind_label = if feed.get("type").and_then(|v| v.as_str()) == Some("live") {
                    "视频号直播"
                } else {
                    "视频号视频"
                };
                let title_display = Self::ellipsize_text(title, 52);
                let (media_assets, extra_assets): (Vec<_>, Vec<_>) = assets
                    .into_iter()
                    .partition(|asset| asset.kind == "media" || asset.kind == "live");
                let has_media_assets = !media_assets.is_empty();
                let has_extra_assets = !extra_assets.is_empty();
                let media_list = media_assets.into_iter().enumerate().fold(
                    div().v_flex().gap_2(),
                    |asset_container, (asset_idx, asset)| {
                        let format_label = if asset.kind == "live" { "FLV" } else { "MP4" };
                        let tint = if asset.kind == "live" {
                            0xffb86b
                        } else {
                            ACCENT
                        };
                        asset_container.child(self.render_compact_download_row(
                            cx,
                            format!("wx-home-media-{capture_idx}-{asset_idx}"),
                            asset.label,
                            asset.subtitle,
                            format_label,
                            "视频号".into(),
                            Some(asset.url),
                            asset.file_name,
                            asset.decrypt_key,
                            asset.enc_len,
                            tint,
                        ))
                    },
                );
                let extra_list = extra_assets.into_iter().enumerate().fold(
                    div().v_flex().gap_2(),
                    |asset_container, (asset_idx, asset)| {
                        let format_label = match asset.kind.as_str() {
                            "cover" | "picture" => "JPG",
                            _ => "MP4",
                        };
                        let icon = match asset.kind.as_str() {
                            "cover" | "picture" => IconName::Frame,
                            _ => IconName::Play,
                        };
                        let tint = match asset.kind.as_str() {
                            "cover" | "picture" => ACCENT_2,
                            _ => ACCENT,
                        };
                        asset_container.child(self.render_media_asset_row(
                            cx,
                            format!("wx-home-extra-{capture_idx}-{asset_idx}"),
                            asset.label,
                            asset.subtitle,
                            format_label,
                            "视频号".into(),
                            Some(asset.url),
                            asset.file_name,
                            asset.decrypt_key,
                            asset.enc_len,
                            asset.cover_url.or_else(|| cover_url.clone()),
                            icon,
                            tint,
                        ))
                    },
                );

                container.child(
                    self.soft_panel()
                        .v_flex()
                        .gap_4()
                        .p_4()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .child(
                                            avatar_url
                                                .clone()
                                                .map(|url| {
                                                    img(url)
                                                        .size(px(44.))
                                                        .rounded_full()
                                                        .border_1()
                                                        .border_color(rgba(SURFACE_BORDER))
                                                        .into_any_element()
                                                })
                                                .unwrap_or_else(|| {
                                                    self.hero_icon(IconName::User, ACCENT_2)
                                                        .into_any_element()
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.))
                                                .v_flex()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(TEXT_PRIMARY))
                                                        .child(title_display),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgba(TEXT_MUTED))
                                                        .child(author_name.to_string()),
                                                ),
                                        ),
                                )
                                .child(self.pill(kind_label.into(), ACCENT)),
                        )
                        .when(has_media_assets, |this| {
                            this.child(
                                div()
                                    .v_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgba(TEXT_FAINT))
                                            .child("视频清晰度"),
                                    )
                                    .child(media_list),
                            )
                        })
                        .when(has_extra_assets, |this| this.child(extra_list)),
                )
            },
        );

        Some(
            self.glass_card()
                .v_flex()
                .gap_5()
                .p_6()
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(self.pill("微信视频号".into(), ACCENT_2))
                                .child(self.pill("全部去重结果".into(), ACCENT)),
                        )
                        .child(
                            div()
                                .text_xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(0xf7fbff))
                                .child("首页视频号数据"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgba(TEXT_FAINT))
                                .child("这里会显示当前已经抓到的全部视频号内容（去重后），并且直接复用首页下载器下载与解密。"),
                        ),
                )
                .child(list)
                .into_any_element(),
        )
    }

    fn hero_icon(&self, icon: IconName, tint: u32) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(72.))
            .rounded_full()
            .bg(linear_gradient(
                135.,
                linear_color_stop(rgba((tint << 8) | 0x55), 0.),
                linear_color_stop(rgba((tint << 8) | 0x14), 1.),
            ))
            .border_1()
            .border_color(rgba((tint << 8) | 0x66))
            .text_color(rgb(tint))
            .text_size(px(28.))
            .child(icon)
    }

    fn render_empty_state(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        match &self.parse_state {
            ParseState::Idle => div()
                .v_flex()
                .gap_4()
                .items_center()
                .justify_center()
                .py_12()
                .child(self.hero_icon(IconName::Inbox, ACCENT))
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT_PRIMARY))
                        .child("等待解析"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgba(TEXT_MUTED))
                        .child("把视频分享链接贴到上面，按 解析 即可。整个页面现在会整体滚动。"),
                )
                .into_any_element(),
            ParseState::Loading => div()
                .v_flex()
                .gap_4()
                .items_center()
                .justify_center()
                .py_12()
                .child(self.hero_icon(IconName::LoaderCircle, ACCENT))
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(ACCENT))
                        .child("正在解析视频…"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgba(TEXT_MUTED))
                        .child("请稍候，界面保持响应。"),
                )
                .into_any_element(),
            ParseState::Error(message) => div()
                .v_flex()
                .gap_4()
                .items_center()
                .justify_center()
                .py_12()
                .child(self.hero_icon(IconName::TriangleAlert, 0xff7b8b))
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xff7b8b))
                        .child("解析失败"),
                )
                .child(
                    div()
                        .max_w(px(420.))
                        .text_sm()
                        .text_color(rgba(0xffffffcc))
                        .child(message.clone()),
                )
                .into_any_element(),
            ParseState::Success(response) => {
                self.render_result_card(response, cx).into_any_element()
            }
        }
    }

    // ---------- Pages ----------

    fn render_home(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let is_loading = matches!(self.parse_state, ParseState::Loading);
        let parse_label: SharedString = match self.parse_state {
            ParseState::Loading => "解析中…".into(),
            _ => "解析".into(),
        };
        let parse_icon = match self.parse_state {
            ParseState::Loading => IconName::LoaderCircle,
            _ => IconName::Play,
        };
        let wx_result = self.render_wx_channels_result(cx);

        div()
            .v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .overflow_y_scrollbar()
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .max_w(px(1040.))
                    .gap_8()
                    .px_6()
                    .py_8()
                    .child(
                        div()
                            .v_flex()
                            .w_full()
                            .items_center()
                            .gap_4()
                            .text_center()
                            .child(self.brand_logo())
                            .child(
                                div()
                                    .text_3xl()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child("VideoUnbox"),
                            )
                            .child(
                                div()
                                    .max_w(px(560.))
                                    .text_sm()
                                    .text_color(rgba(TEXT_MUTED))
                                    .child("把抖音/TikTok/小红书的整段分享文案直接贴进来，自动提取链接、解析资源；如果你已经抓到了视频号数据，也会直接在首页按同样方式展示。"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap_2()
                                    .pt_1()
                                    .child(self.pill("TikTok".into(), ACCENT))
                                    .child(self.pill("抖音".into(), ACCENT_2))
                                    .child(self.pill("小红书".into(), 0xff7b8b))
                                    .child(self.pill("Instagram".into(), 0xffb86b)),
                            ),
                    )
                    .child(
                        self.glass_card().child(
                            div()
                                .v_flex()
                                .gap_6()
                                .p_6()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_4()
                                        .child(
                                            div()
                                                .v_flex()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_lg()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(TEXT_PRIMARY))
                                                        .child("粘贴分享文案或原始链接"),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgba(TEXT_FAINT))
                                                        .child("点击解析前会自动从整段分享文案中提取第一个 http/https 链接，不需要额外点“提取”。"),
                                                ),
                                        )
                                        .child(
                                            self.pill("Auto Extract".into(), ACCENT),
                                        ),
                                )
                                .child(
                                    self.soft_panel()
                                        .v_flex()
                                        .gap_3()
                                        .p_4()
                                        .child(
                                            Input::new(&self.url_input)
                                                .cleanable(true)
                                                .large()
                                                .w_full()
                                                .prefix(
                                                    div()
                                                        .pl_2()
                                                        .text_color(rgba(TEXT_MUTED))
                                                        .child(IconName::Globe),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_3()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgba(TEXT_FAINT))
                                                        .child("支持抖音口令文案、TikTok 分享链接、小红书分享文本"),
                                                )
                                                .child(
                                                    Button::new("parse-button")
                                                        .primary()
                                                        .large()
                                                        .icon(parse_icon)
                                                        .label(parse_label)
                                                        .disabled(is_loading)
                                                        .on_click(cx.listener(Self::on_parse_click)),
                                                ),
                                        ),
                                ),
                        ),
                    )
                    .child(
                        self.glass_card()
                            .w_full()
                            .min_h(px(360.))
                            .child(
                                div()
                                    .w_full()
                                    .min_h(px(360.))
                                    .p_7()
                                    .child(self.render_empty_state(cx)),
                            ),
                    )
                    .when_some(wx_result, |this, section| this.child(section)),
            )
            .into_any_element()
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let key_status: SharedString = if self.settings.api_key.is_empty() {
            "未配置（将以匿名方式调用接口）".into()
        } else {
            format!("已配置 · {} 个字符", self.settings.api_key.len()).into()
        };
        let path_status: SharedString = self.settings.effective_download_path().into();
        let backend = wx_backend::snapshot();
        let backend_status: SharedString = if backend.running {
            format!(
                "运行中 · API {} · Proxy {}",
                backend.api_addr, backend.proxy_addr
            )
            .into()
        } else {
            "未启动".into()
        };
        let backend_mode: SharedString = backend
            .launch_mode
            .unwrap_or_else(|| "尚未启动".to_string())
            .into();
        let backend_error: SharedString = backend
            .last_error
            .unwrap_or_else(|| "无".to_string())
            .into();
        let backend_hint: SharedString = backend.tooling_hint.clone().into();
        let cert_status: SharedString = if backend.cert_trusted {
            "已信任".into()
        } else if backend.cert_installed {
            "已找到但未信任".into()
        } else {
            "未检测到".into()
        };
        let proxy_status: SharedString = if backend.proxy_configured {
            "已检测到系统代理指向 VideoUnbox（停止后记得手动关闭）".into()
        } else {
            "未检测到系统代理指向 VideoUnbox".into()
        };
        let verbose_status: SharedString = if backend.verbose_logging {
            "详细模式".into()
        } else {
            "普通模式".into()
        };
        let injection_status: SharedString = "始终启用".into();
        div()
            .v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .overflow_y_scrollbar()
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .max_w(px(760.))
                    .gap_6()
                    .px_6()
                    .py_8()
                    // Header with back button
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(self.brand_logo())
                                    .child(
                                        div()
                                            .v_flex()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xl()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(TEXT_PRIMARY))
                                                    .child("设置"),
                                            )
                                            .child(
                                                div()
                                                    .max_w(px(320.))
                                                    .text_xs()
                                                    .text_color(rgba(TEXT_MUTED))
                                                    .child("配置 API Key、下载路径与工具行为。整体样式与首页保持统一。"),
                                            ),
                                    ),
                            )
                            .child(
                                Button::new("settings-back")
                                    .ghost()
                                    .icon(IconName::ArrowLeft)
                                    .label("返回")
                                    .on_click(cx.listener(Self::close_settings)),
                            ),
                    )
                    // API Key card
                    .child(
                        self.glass_card()
                            .v_flex()
                            .gap_4()
                            .p_5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(self.section_header(
                                        IconName::Asterisk,
                                        ACCENT,
                                        "API Key",
                                        Some(
                                            "调用解析接口所需的鉴权凭证（可选）".into(),
                                        ),
                                    ))
                                    .child(
                                        Button::new("apizero-link")
                                            .primary()
                                            .icon(IconName::ExternalLink)
                                            .label("申请 / 管理 Key")
                                            .on_click(cx.listener(Self::on_open_apizero)),
                                    ),
                            )
                            .child(
                                Input::new(&self.key_input)
                                    .cleanable(true)
                                    .large()
                                    .w_full()
                                    .prefix(
                                        div()
                                            .pl_2()
                                            .text_color(rgba(TEXT_MUTED))
                                            .child(IconName::Asterisk),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_xs()
                                            .text_color(rgba(TEXT_FAINT))
                                            .child(IconName::Info)
                                            .child(key_status),
                                    )
                                    .child(
                                        Button::new("save-key")
                                            .primary()
                                            .icon(IconName::Check)
                                            .label("保存 Key")
                                            .on_click(cx.listener(Self::on_save_key)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .px_3()
                                    .py_2()
                                    .rounded_lg()
                                    .bg(rgba((ACCENT << 8) | 0x14))
                                    .border_1()
                                    .border_color(rgba((ACCENT << 8) | 0x33))
                                    .text_xs()
                                    .text_color(rgba(0xc8e9ffcc))
                                    .child(IconName::Globe)
                                    .child(
                                        "没有 Key？点击右上角 申请 / 管理 Key 跳转到 https://www.apizero.cn/",
                                    ),
                            ),
                    )
                    // Download path card
                    .child(
                        self.glass_card()
                            .v_flex()
                            .gap_4()
                            .p_5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(self.section_header(
                                        IconName::FolderOpen,
                                        ACCENT_2,
                                        "下载路径",
                                        Some(
                                            "解析后保存视频 / 封面 / 音频文件的目录"
                                                .into(),
                                        ),
                                    ))
                                    .child(
                                        Button::new("open-download-path")
                                            .primary()
                                            .icon(IconName::ExternalLink)
                                            .label("打开目录")
                                            .on_click(cx.listener(Self::on_open_download_path)),
                                    ),
                            )
                            .child(
                                Input::new(&self.path_input)
                                    .cleanable(true)
                                    .large()
                                    .w_full()
                                    .prefix(
                                        div()
                                            .pl_2()
                                            .text_color(rgba(TEXT_MUTED))
                                            .child(IconName::Folder),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_xs()
                                            .text_color(rgba(TEXT_FAINT))
                                            .child(IconName::Info)
                                            .child(path_status),
                                    )
                                    .child(
                                        Button::new("choose-path")
                                            .ghost()
                                            .icon(IconName::FolderOpen)
                                            .label("选择路径")
                                            .on_click(cx.listener(Self::on_choose_download_path)),
                                    )
                                    .child(
                                        Button::new("save-path")
                                            .primary()
                                            .icon(IconName::Check)
                                            .label("保存路径")
                                            .on_click(cx.listener(Self::on_save_path)),
                                    ),
                            ),
                    )
                    .child(
                        self.glass_card()
                            .v_flex()
                            .gap_4()
                            .p_5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(self.section_header(
                                        IconName::Frame,
                                        ACCENT,
                                        "微信视频号后端",
                                        Some(
                                            "当前为纯 Rust 复刻版后端，可由 GPUI 统一托管启动 / 代理 / 抓包 / 日志。".into(),
                                        ),
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(
                                                Button::new("start-wx-backend")
                                                    .primary()
                                                    .icon(IconName::Play)
                                                    .label("启动")
                                                    .disabled(backend.running)
                                                    .on_click(cx.listener(Self::on_start_wx_backend)),
                                            )
                                            .child(
                                                Button::new("stop-wx-backend")
                                                    .ghost()
                                                    .icon(IconName::Close)
                                                    .label("停止")
                                                    .disabled(!backend.running)
                                                    .on_click(cx.listener(Self::on_stop_wx_backend)),
                                            ),
                                    ),
                            )
                            .child(self.info_row("运行状态", backend_status))
                            .child(self.info_row("启动方式", backend_mode))
                            .child(
                                self.control_row(
                                    "完整注入",
                                    injection_status,
                                    "现已统一切换为 go 版思路的完整注入模式：注入页面脚本、回传 profile，并配合运行时 JS patch 提取视频数据。",
                                    Button::new("wx-injection-always-on")
                                        .primary()
                                        .icon(IconName::CircleCheck)
                                        .label("已内置"),
                                ),
                            )
                            .child(
                                self.control_row(
                                    "详细日志",
                                    verbose_status,
                                    "开启后会额外记录 should_intercept、请求方法、路径、响应状态、是否识别为 channels 数据。",
                                    Button::new("toggle-wx-verbose")
                                        .ghost()
                                        .icon(if self.settings.wx_verbose_logs {
                                            IconName::Bell
                                        } else {
                                            IconName::Info
                                        })
                                        .label(if self.settings.wx_verbose_logs {
                                            "关闭日志"
                                        } else {
                                            "开启日志"
                                        })
                                        .on_click(cx.listener(Self::on_toggle_wx_verbose_logs)),
                                ),
                            )
                            .child(self.info_row("根证书", cert_status))
                            .child(self.info_row("系统代理", proxy_status))
                            .child(self.info_row("证书详情", backend.cert_status_detail))
                            .child(self.info_row("代理详情", backend.proxy_status_detail))
                            .when(cfg!(target_os = "windows") && !backend.cert_installed, |this| {
                                let cmd = format!(
                                    "certutil -addstore Root \"{}\"",
                                    backend.ca_cert_path.to_string_lossy()
                                );
                                this.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            Button::new("install-wx-cert")
                                                .primary()
                                                .icon(IconName::Check)
                                                .label("一键安装并信任证书")
                                                .on_click(cx.listener(Self::on_install_wx_cert)),
                                        )
                                        .child(
                                            Clipboard::new("copy-cert-install-cmd")
                                                .value(cmd)
                                                .tooltip("复制手动安装命令"),
                                        ),
                                )
                            })
                            .child(self.info_row_compact(
                                "Runtime 目录",
                                backend.runtime_dir.to_string_lossy().to_string(),
                                62,
                            ))
                            .child(self.info_row_compact(
                                "配置文件",
                                backend.config_path.to_string_lossy().to_string(),
                                62,
                            ))
                            .child(self.info_row_compact(
                                "根证书文件",
                                backend.ca_cert_path.to_string_lossy().to_string(),
                                62,
                            ))
                            .child(self.info_row_compact(
                                "主日志",
                                backend.log_path.to_string_lossy().to_string(),
                                62,
                            ))
                            .child(self.info_row_compact(
                                "GPUI 启动日志",
                                backend.bootstrap_log_path.to_string_lossy().to_string(),
                                62,
                            ))
                            .child(self.info_row("最后错误", backend_error))
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_2()
                                    .px_3()
                                    .py_3()
                                    .rounded_lg()
                                    .bg(rgba((ACCENT_2 << 8) | 0x12))
                                    .border_1()
                                    .border_color(rgba((ACCENT_2 << 8) | 0x28))
                                    .text_xs()
                                    .text_color(rgba(TEXT_MUTED))
                                    .child(IconName::Info)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .text_xs()
                                            .line_height(px(18.))
                                            .child(self.compact_path(backend_hint.as_ref(), 120)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        Button::new("open-wx-runtime")
                                            .primary()
                                            .icon(IconName::FolderOpen)
                                            .label("打开 Runtime")
                                            .on_click(cx.listener(Self::on_open_wx_backend_dir)),
                                    )
                                    .child(
                                        Button::new("open-wx-config")
                                            .primary()
                                            .icon(IconName::Settings)
                                            .label("打开配置")
                                            .on_click(cx.listener(Self::on_open_wx_backend_config)),
                                    )
                                    .child(
                                        Button::new("open-wx-logs")
                                            .primary()
                                            .icon(IconName::Info)
                                            .label("打开日志")
                                            .on_click(cx.listener(Self::on_open_wx_backend_logs)),
                                    )
                                    .child(
                                        Button::new("open-wx-cert")
                                            .primary()
                                            .icon(IconName::Frame)
                                            .label("打开证书文件")
                                            .on_click(cx.listener(Self::on_open_wx_cert)),
                                    )
                                    .child(
                                        Button::new("download-wx-cert")
                                            .primary()
                                            .icon(IconName::File)
                                            .label("下载证书")
                                            .disabled(!backend.running)
                                            .on_click(cx.listener(Self::on_download_wx_cert)),
                                    )
                                    .child(
                                        Button::new("open-wx-api")
                                            .primary()
                                            .icon(IconName::ExternalLink)
                                            .label("打开 API")
                                            .disabled(!backend.running)
                                            .on_click(cx.listener(Self::on_open_wx_api)),
                                    )
                                    .child(
                                        Button::new("open-wx-capture-api")
                                            .primary()
                                            .icon(IconName::Globe)
                                            .label("抓包 JSON")
                                            .disabled(!backend.running)
                                            .on_click(cx.listener(Self::on_open_wx_capture_api)),
                                    )
                                    .child(
                                        Button::new("open-channels-page")
                                            .primary()
                                            .icon(IconName::Inbox)
                                            .label("Channels 数据")
                                            .on_click(cx.listener(Self::open_channels_page)),
                                    ),
                            ),
                    )
                    .child(
                        self.glass_card()
                            .v_flex()
                            .gap_3()
                            .p_5()
                            .child(self.section_header(
                                IconName::CircleCheck,
                                ACCENT_2,
                                "证书与代理说明",
                                Some("证书与代理都改为手动处理；程序现在只检测状态，不再自动修改系统代理。".into()),
                            ))
                            .child(self.info_row(
                                "步骤 1：准备证书",
                                "先启动后端，再点上方“打开证书文件”或“下载证书”。证书文件是 mitm_ca.cer。",
                            ))
                            .child(self.info_row(
                                "步骤 2：安装证书",
                                "双击证书导入“钥匙串访问”，建议导入到“登录”或“系统”钥匙串，然后把信任改成“始终信任”。",
                            ))
                            .child(self.info_row(
                                "普通模式（无 Clash）",
                                "安装证书后，请手动把系统 HTTP / HTTPS 代理或你的代理软件规则指向 127.0.0.1:2023；程序不会再自动改系统代理。",
                            ))
                            .child(self.info_row(
                                "Clash 模式（推荐给你）",
                                "如果你使用 Clash，请在 Clash 里把 qq.com / weixin.qq.com 相关流量转发到 127.0.0.1:2023，并确保相关请求能进 VideoUnbox。",
                            ))
                            .child(self.info_row(
                                "验证",
                                "配置完成后，这里会显示是否检测到系统代理指向 VideoUnbox；日志里应出现 channels.weixin.qq.com / res.wx.qq.com 的请求与响应。finder.video.qq.com 仍按 go 版思路保持直连。",
                            ))
                            .child(self.info_row(
                                "日志模式",
                                "如果视频号进不去，先点“开启详细日志”再复现一次。日志会额外记录 should_intercept、请求方法、路径、响应状态、是否成功识别为 channels 数据。",
                            ))
                            .child(self.info_row(
                                "完整注入模式",
                                "已不再保留“最小注入”开关。现在默认走完整注入：页面脚本会主动整理 feed/profile 数据并回传本地，方向与 go 版本一致。",
                            ))
                            .child(self.info_row(
                                "关闭说明",
                                "停止 VideoUnbox 后端不会再改回任何代理，因为程序已不再自动修改系统代理。",
                            )),
                    )
                    // About card
                    .child(
                        self.glass_card()
                            .v_flex()
                            .gap_3()
                            .p_5()
                            .child(self.section_header(
                                IconName::Info,
                                ACCENT_2,
                                "关于 VideoUnbox",
                                Some("基于 Rust + GPUI + GPUI Component 构建".into()),
                            ))
                            .child(self.info_row("版本", env!("CARGO_PKG_VERSION")))
                            .child(self.info_row("解析接口", "https://v1.apizero.cn/videoparse"))
                            .child(self.info_row("UI 风格", "深色 · 玻璃质感")),
                    ),
            )
            .into_any_element()
    }

    fn render_channels(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let backend = wx_backend::snapshot();

        div()
            .v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .overflow_y_scrollbar()
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .max_w(px(820.))
                    .gap_6()
                    .px_6()
                    .py_8()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_xl()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .child("Channels 数据"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgba(TEXT_MUTED))
                                            .child("展示 Rust 代理抓到并归一化后的微信视频号数据（已去重）。"),
                                    ),
                            )
                            .child(
                                Button::new("channels-back")
                                    .ghost()
                                    .icon(IconName::ArrowLeft)
                                    .label("返回设置")
                                    .on_click(cx.listener(Self::close_channels_page)),
                            ),
                    )
                    .child(
                        self.glass_card()
                            .v_flex()
                            .gap_4()
                            .p_5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(self.section_header(
                                        IconName::Inbox,
                                        ACCENT_2,
                                        "抓包预览（已去重）",
                                        Some("同类数据按内容去重，只保留最新记录。".into()),
                                    ))
                                    .child(
                                        Button::new("channels-open-json")
                                            .ghost()
                                            .icon(IconName::Globe)
                                            .label("打开 JSON")
                                            .disabled(!backend.running)
                                            .on_click(cx.listener(Self::on_open_wx_capture_api)),
                                    ),
                            )
                            .child(if backend.capture_preview.is_empty() {
                                div()
                                    .text_xs()
                                    .text_color(rgba(TEXT_MUTED))
                                    .child("还没有可展示的 channels 数据。请先启动后端，并确认根证书与代理已成功配置。")
                                    .into_any_element()
                            } else {
                                backend
                                    .capture_preview
                                    .iter()
                                    .fold(div().v_flex().gap_3(), |container, item| {
                                        let summary = item
                                            .data
                                            .get("feed")
                                            .and_then(|v| v.get("title"))
                                            .and_then(|v| v.as_str())
                                            .map(|v| v.to_string())
                                            .or_else(|| {
                                                item.data
                                                    .get("contact")
                                                    .and_then(|v| v.get("nickname"))
                                                    .and_then(|v| v.as_str())
                                                    .map(|v| v.to_string())
                                            })
                                            .or_else(|| {
                                                item.data
                                                    .get("list")
                                                    .and_then(|v| v.as_array())
                                                    .map(|v| format!("{} items", v.len()))
                                            })
                                            .unwrap_or_else(|| "captured".to_string());
                                        let full_path = format!(
                                            "{}{}",
                                            item.path,
                                            if item.query.is_empty() {
                                                "".to_string()
                                            } else {
                                                format!("?{}", item.query)
                                            }
                                        );
                                        container.child(
                                            div()
                                                .v_flex()
                                                .gap_2()
                                                .p_3()
                                                .rounded_xl()
                                                .bg(rgba(0xffffff08))
                                                .border_1()
                                                .border_color(rgba(SURFACE_BORDER_SOFT))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_3()
                                                        .child(self.kv_pill("类型", item.kind.clone()))
                                                        .child(self.kv_pill("摘要", self.compact_path(&summary, 44))),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgba(TEXT_MUTED))
                                                        .child(self.compact_path(&full_path, 92)),
                                                ),
                                        )
                                    })
                                    .into_any_element()
                            }),
                    ),
            )
            .into_any_element()
    }
}

pub fn request_window(page: AppPage) {
    if let Ok(mut pending) = pending_page_store().lock() {
        *pending = Some(page);
    }
}

fn take_pending_page() -> Option<AppPage> {
    pending_page_store()
        .lock()
        .ok()
        .and_then(|mut pending| pending.take())
}

impl gpui::Render for VideoParserView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_settings = cx.listener(Self::open_settings);
        let is_settings = self.page == AppPage::Settings;
        let is_channels = self.page == AppPage::Channels;
        let is_windows = cfg!(target_os = "windows");

        div()
            .v_flex()
            .size_full()
            .bg(if is_windows {
                rgb(0x111827)
            } else {
                rgba(0x00000000)
            })
            .when(!is_windows, |this| {
                this.bg(linear_gradient(
                    160.,
                    linear_color_stop(rgba(0x09111c55), 0.),
                    linear_color_stop(rgba(0x1710284a), 1.),
                ))
                .child(self.frosted_overlay())
            })
            .child(if is_windows {
                div()
                    .flex()
                    .w_full()
                    .h(px(48.))
                    .items_center()
                    .justify_between()
                    .px_5()
                    .bg(rgb(0x0f172a))
                    .border_b_1()
                    .border_color(rgba(0xffffff12))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(26.))
                                    .rounded_full()
                                    .bg(linear_gradient(
                                        145.,
                                        linear_color_stop(rgba(0x8fe8ffcc), 0.),
                                        linear_color_stop(rgba(0xa580ff88), 1.),
                                    ))
                                    .text_color(rgb(0x09111f))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .font_weight(FontWeight::BOLD)
                                            .child("VU"),
                                    ),
                            )
                            .child(
                                div()
                                    .v_flex()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(0xeaf2ff))
                                            .child("VideoUnbox"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgba(0xffffff88))
                                            .child("extract · parse · save"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(if is_settings || is_channels {
                                if is_channels {
                                    Button::new("toolbar-back-channels")
                                        .ghost()
                                        .label("返回")
                                        .on_click(cx.listener(Self::close_channels_page))
                                } else {
                                    Button::new("toolbar-back-settings")
                                        .ghost()
                                        .label("返回")
                                        .on_click(cx.listener(Self::close_settings))
                                }
                            } else {
                                Button::new("toolbar-settings")
                                    .ghost()
                                    .label("设置")
                                    .on_click(on_settings)
                            })
                            .when(!is_windows, |this| this.child(self.menu_bar.clone())),
                    )
                    .into_any_element()
            } else {
                TitleBar::new()
                    .child(
                        div()
                            .flex()
                            .w_full()
                            .h_full()
                            .items_center()
                            .justify_between()
                            .pl_24()
                            .pr_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(22.))
                                            .rounded_full()
                                            .bg(linear_gradient(
                                                145.,
                                                linear_color_stop(rgba(0x8fe8ff88), 0.),
                                                linear_color_stop(rgba(0xa580ff55), 1.),
                                            ))
                                            .text_color(rgb(0x09111f))
                                            .child(
                                                div()
                                                    .text_size(px(9.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .child("VU"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(ACCENT))
                                            .child("VideoUnbox"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgba(TEXT_FAINT))
                                            .child("· extract · parse · save"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(if is_settings || is_channels {
                                        if is_channels {
                                            Button::new("titlebar-back-channels")
                                                .ghost()
                                                .icon(IconName::ArrowLeft)
                                                .on_click(cx.listener(Self::close_channels_page))
                                        } else {
                                            Button::new("titlebar-back-settings")
                                                .ghost()
                                                .icon(IconName::ArrowLeft)
                                                .on_click(cx.listener(Self::close_settings))
                                        }
                                    } else {
                                        Button::new("titlebar-settings")
                                            .ghost()
                                            .icon(IconName::Settings)
                                            .on_click(on_settings)
                                    })
                                    .child(self.menu_bar.clone()),
                            ),
                    )
                    .into_any_element()
            })
            // Page body
            .child(div().flex_1().size_full().child(if is_settings {
                self.render_settings(cx)
            } else if is_channels {
                self.render_channels(cx)
            } else {
                self.render_home(cx)
            }))
    }
}

fn set_page_for_window(window: gpui::AnyWindowHandle, page: AppPage, cx: &mut App) -> bool {
    window
        .update(cx, |root_view, window, cx| {
            let Ok(root) = root_view.downcast::<Root>() else {
                return false;
            };
            let content = root.read(cx).view().clone();
            let Ok(view) = content.downcast::<VideoParserView>() else {
                return false;
            };

            view.update(cx, |view, cx| {
                if page == AppPage::Settings {
                    let key_value = view.settings.api_key.clone();
                    view.key_input
                        .update(cx, |input, cx| input.set_value(key_value, window, cx));
                    let path_value = view.settings.download_path.clone();
                    view.path_input
                        .update(cx, |input, cx| input.set_value(path_value, window, cx));
                }
                view.page = page;
                cx.notify();
            });

            window.activate_window();
            true
        })
        .unwrap_or(false)
}

fn focus_existing_window_for_page(page: AppPage, cx: &mut App) -> bool {
    let window = cx
        .active_window()
        .or_else(|| cx.windows().into_iter().next());
    let Some(window) = window else {
        return false;
    };

    cx.activate(true);
    set_page_for_window(window, page, cx)
}

fn open_window_for_page(page: AppPage, cx: &mut App) {
    cx.spawn(async move |cx| {
        let options = {
            #[cfg(target_os = "windows")]
            {
                WindowOptions {
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some("VideoUnbox".into()),
                        appears_transparent: false,
                        ..Default::default()
                    }),
                    window_background: WindowBackgroundAppearance::Opaque,
                    ..Default::default()
                }
            }

            #[cfg(not(target_os = "windows"))]
            {
                WindowOptions {
                    titlebar: Some(TitleBar::title_bar_options()),
                    window_background: WindowBackgroundAppearance::Blurred,
                    ..Default::default()
                }
            }
        };

        cx.open_window(options, |window, cx| {
            VideoParserView::init_app(window, cx);
            window.on_window_should_close(cx, |_, cx| {
                cx.hide();
                false
            });
            let view = cx.new(|cx| VideoParserView::new_with_page(page, window, cx));
            cx.new(|cx| {
                let base = Root::new(view, window, cx).text_color(Theme::global(cx).foreground);
                if cfg!(target_os = "windows") {
                    base.bg(rgb(0x111827)).font_family("Microsoft YaHei")
                } else {
                    base.bg(rgba(0x05081200))
                }
            })
        })
        .expect("failed to open VideoUnbox window");
    })
    .detach();
}

pub fn open_main_window(cx: &mut App) {
    if !focus_existing_window_for_page(AppPage::Home, cx) {
        open_window_for_page(AppPage::Home, cx);
    }
}

pub fn open_settings_window(cx: &mut App) {
    if !focus_existing_window_for_page(AppPage::Settings, cx) {
        open_window_for_page(AppPage::Settings, cx);
    }
}

pub fn open_channels_window(cx: &mut App) {
    if !focus_existing_window_for_page(AppPage::Channels, cx) {
        open_window_for_page(AppPage::Channels, cx);
    }
}

pub fn handle_reopen(cx: &mut App) {
    match take_pending_page().unwrap_or(AppPage::Home) {
        AppPage::Home => {
            if !focus_existing_window_for_page(AppPage::Home, cx) {
                open_main_window(cx);
            }
        }
        AppPage::Settings => {
            if !focus_existing_window_for_page(AppPage::Settings, cx) {
                open_settings_window(cx);
            }
        }
        AppPage::Channels => {
            if !focus_existing_window_for_page(AppPage::Channels, cx) {
                open_channels_window(cx);
            }
        }
    }
}
