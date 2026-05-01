use anyhow::{anyhow, bail, Context, Result};
use http_body_util::{BodyExt, Full};
use hudsucker::{
    certificate_authority::RcgenAuthority,
    hyper::{body::Bytes, Request as HyperRequest, Response as HyperResponse},
    rcgen::{
        BasicConstraints, CertificateParams as RcCertificateParams, DnType, IsCa, Issuer,
        KeyPair as RcKeyPair, KeyUsagePurpose,
    },
    rustls::crypto::aws_lc_rs,
    Body as ProxyBody, HttpContext, HttpHandler, Proxy, RequestOrResponse,
};
use regex::Regex;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex, OnceLock,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
use tracing_subscriber::fmt::MakeWriter;
use url::{form_urlencoded, Url};

use crate::downloader::{spawn_download, DownloadEvent, DownloadHandle};

const API_ADDR: &str = "127.0.0.1:2022";
const PROXY_ADDR: &str = "127.0.0.1:2023";
const DEFAULT_ENC_LEN: u32 = 131072;
const CAPTURE_LIMIT: usize = 300;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DebugSection {
    pub error: bool,
}

impl Default for DebugSection {
    fn default() -> Self {
        Self { error: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PagespySection {
    pub enabled: bool,
}

impl Default for PagespySection {
    fn default() -> Self {
        Self { enabled: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteServerSection {
    pub enabled: bool,
    pub protocol: String,
    pub hostname: String,
    pub port: u16,
}

impl Default for RemoteServerSection {
    fn default() -> Self {
        Self {
            enabled: false,
            protocol: "http".to_string(),
            hostname: "192.168.2.1".to_string(),
            port: 2022,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadSection {
    #[serde(rename = "defaultHighest")]
    pub default_highest: bool,
    #[serde(rename = "filenameTemplate")]
    pub filename_template: String,
    pub dir: String,
    #[serde(rename = "pauseWhenDownload")]
    pub pause_when_download: bool,
    #[serde(rename = "playDoneAudio")]
    pub play_done_audio: bool,
    pub frontend: bool,
    #[serde(rename = "forceCheckAllFeeds")]
    pub force_check_all_feeds: bool,
    #[serde(rename = "remoteServer")]
    pub remote_server: RemoteServerSection,
}

impl Default for DownloadSection {
    fn default() -> Self {
        Self {
            default_highest: false,
            filename_template: "{{filename}}_{{spec}}".to_string(),
            dir: crate::platform::default_download_dir()
                .to_string_lossy()
                .to_string(),
            pause_when_download: false,
            play_done_audio: true,
            frontend: false,
            force_check_all_feeds: false,
            remote_server: RemoteServerSection::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApiSection {
    pub protocol: String,
    pub hostname: String,
    pub port: u16,
}

impl Default for ApiSection {
    fn default() -> Self {
        Self {
            protocol: "http".to_string(),
            hostname: "127.0.0.1".to_string(),
            port: 2022,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProxySection {
    pub system: bool,
    pub hostname: String,
    pub port: u16,
    #[serde(rename = "skipInstallRootCert")]
    pub skip_install_root_cert: bool,
}

impl Default for ProxySection {
    fn default() -> Self {
        Self {
            system: true,
            hostname: "127.0.0.1".to_string(),
            port: 2023,
            skip_install_root_cert: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChannelsSection {
    #[serde(rename = "disableLocationToHome")]
    pub disable_location_to_home: bool,
}

impl Default for ChannelsSection {
    fn default() -> Self {
        Self {
            disable_location_to_home: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MpRemoteServerSection {
    pub protocol: String,
    pub hostname: String,
    pub port: u16,
}

impl Default for MpRemoteServerSection {
    fn default() -> Self {
        Self {
            protocol: "http".to_string(),
            hostname: String::new(),
            port: 80,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MpSection {
    pub disabled: bool,
    #[serde(rename = "remoteServer")]
    pub remote_server: MpRemoteServerSection,
    #[serde(rename = "refreshToken")]
    pub refresh_token: String,
    #[serde(rename = "tokenFilepath")]
    pub token_filepath: String,
    #[serde(rename = "refreshSkipMinutes")]
    pub refresh_skip_minutes: u32,
    #[serde(rename = "maxWebsocketClients")]
    pub max_websocket_clients: u32,
}

impl Default for MpSection {
    fn default() -> Self {
        Self {
            disabled: true,
            remote_server: MpRemoteServerSection::default(),
            refresh_token: "wx_channels_download".to_string(),
            token_filepath: String::new(),
            refresh_skip_minutes: 20,
            max_websocket_clients: 5,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudflareSection {
    #[serde(rename = "accountId")]
    pub account_id: String,
    #[serde(rename = "apiToken")]
    pub api_token: String,
    #[serde(rename = "refreshToken")]
    pub refresh_token: String,
    #[serde(rename = "adminToken")]
    pub admin_token: String,
    #[serde(rename = "workerName")]
    pub worker_name: String,
    #[serde(rename = "d1Name")]
    pub d1_name: String,
}

impl Default for CloudflareSection {
    fn default() -> Self {
        Self {
            account_id: String::new(),
            api_token: String::new(),
            refresh_token: "wx_channels_download".to_string(),
            admin_token: String::new(),
            worker_name: "mp-rss-api".to_string(),
            d1_name: "mp-rss-db".to_string(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WxConfigFile {
    pub debug: DebugSection,
    pub pagespy: PagespySection,
    pub download: DownloadSection,
    pub api: ApiSection,
    pub proxy: ProxySection,
    pub channels: ChannelsSection,
    pub mp: MpSection,
    pub cloudflare: CloudflareSection,
}

#[derive(Clone, Debug)]
pub struct BackendSnapshot {
    pub running: bool,
    pub runtime_dir: PathBuf,
    pub config_path: PathBuf,
    pub ca_cert_path: PathBuf,
    pub log_path: PathBuf,
    pub bootstrap_log_path: PathBuf,
    pub api_addr: String,
    pub proxy_addr: String,
    pub launch_mode: Option<String>,
    pub verbose_logging: bool,
    pub injection_enabled: bool,
    pub cert_installed: bool,
    pub cert_trusted: bool,
    pub proxy_configured: bool,
    pub cert_status_detail: String,
    pub proxy_status_detail: String,
    pub capture_preview: Vec<NormalizedChannelsCapture>,
    pub tooling_hint: String,
    pub last_error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskStatus {
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
}

impl TaskStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone)]
struct DownloadTask {
    id: String,
    url: String,
    file_name: String,
    dir: String,
    target_path: PathBuf,
    status: TaskStatus,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    decrypt_key: Option<u64>,
    enc_len: u32,
    error: Option<String>,
    created_at: u64,
    updated_at: u64,
    labels: HashMap<String, String>,
    handle: Option<DownloadHandle>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TaskDto {
    pub id: String,
    pub url: String,
    pub file_name: String,
    pub dir: String,
    pub path: String,
    pub status: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub decrypt_key: Option<u64>,
    pub enc_len: u32,
    pub error: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
    pub labels: HashMap<String, String>,
}

impl From<&DownloadTask> for TaskDto {
    fn from(value: &DownloadTask) -> Self {
        Self {
            id: value.id.clone(),
            url: value.url.clone(),
            file_name: value.file_name.clone(),
            dir: value.dir.clone(),
            path: value.target_path.to_string_lossy().to_string(),
            status: value.status.as_str().to_string(),
            downloaded_bytes: value.downloaded_bytes,
            total_bytes: value.total_bytes,
            decrypt_key: value.decrypt_key,
            enc_len: value.enc_len,
            error: value.error.clone(),
            created_at: value.created_at,
            updated_at: value.updated_at,
            labels: value.labels.clone(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct CreateDownloadTaskPayload {
    url: String,
    #[serde(default)]
    filename: String,
    #[serde(default)]
    dir: String,
    #[serde(default)]
    extra: HashMap<String, String>,
    #[serde(default)]
    decrypt_key: Option<u64>,
    #[serde(default)]
    enc_len: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct TaskIdPayload {
    id: String,
}

#[derive(Clone, Debug, Serialize)]
struct ChannelsFeedAccount {
    username: String,
    nickname: String,
    avatar_url: String,
}

#[derive(Clone, Debug, Serialize)]
struct ChannelsFeedProfile {
    id: String,
    nonce_id: String,
    source_url: String,
    url: String,
    title: String,
    decrypt_key: String,
    cover_url: String,
    cover_width: i64,
    cover_height: i64,
    duration: i64,
    file_size: i64,
    created_at: i64,
    contact: ChannelsFeedAccount,
}

#[derive(Clone, Debug, Serialize)]
struct ChannelsContactItem {
    username: String,
    nickname: String,
    avatar_url: String,
    signature: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct NormalizedChannelsCapture {
    pub kind: String,
    pub capture_id: u64,
    pub ts: u64,
    pub host: String,
    pub path: String,
    pub query: String,
    pub request: Option<serde_json::Value>,
    pub data: serde_json::Value,
}

#[derive(Clone, Debug)]
pub struct WxDownloadAsset {
    pub kind: String,
    pub label: String,
    pub subtitle: String,
    pub file_name: String,
    pub url: String,
    pub cover_url: Option<String>,
    pub decrypt_key: Option<u64>,
    pub enc_len: u32,
}

#[derive(Clone, Debug, Serialize)]
struct CaptureRecord {
    id: u64,
    ts: u64,
    client_addr: String,
    scheme: String,
    method: String,
    host: String,
    path: String,
    query: String,
    request_headers: HashMap<String, String>,
    request_body_text: String,
    response_status: u16,
    response_headers: HashMap<String, String>,
    response_body_text: String,
    response_json: Option<serde_json::Value>,
    extracted_data: Option<serde_json::Value>,
}

#[derive(Clone, Debug)]
struct CaptureDraft {
    id: u64,
    ts: u64,
    client_addr: String,
    scheme: String,
    method: String,
    host: String,
    path: String,
    query: String,
    request_headers: HashMap<String, String>,
    request_body_text: String,
}

#[derive(Debug, Deserialize)]
struct InjectedCapturePayload {
    url: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    status: u16,
    #[serde(default)]
    request_body: String,
    #[serde(default)]
    response_body: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct InjectedChannelContact {
    #[serde(default)]
    id: String,
    #[serde(default)]
    nickname: String,
    #[serde(default, rename = "avatar_url")]
    avatar_url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct InjectedChannelMediaSpec {
    #[serde(default, rename = "fileFormat")]
    file_format: String,
    #[serde(default)]
    width: i64,
    #[serde(default)]
    height: i64,
    #[serde(default, rename = "durationMs")]
    duration_ms: i64,
    #[serde(default, rename = "levelOrder")]
    level_order: i64,
    #[serde(default, rename = "codingFormat")]
    coding_format: String,
    #[serde(default)]
    codec: String,
    #[serde(default, rename = "videoBitrate")]
    video_bitrate: i64,
    #[serde(default, rename = "audioBitrate")]
    audio_bitrate: i64,
    #[serde(default, rename = "bitRate")]
    bit_rate: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct InjectedChannelPicture {
    #[serde(default)]
    url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct InjectedChannelMediaProfile {
    #[serde(default)]
    r#type: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    nonce_id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    cover_url: String,
    #[serde(default)]
    contact: Option<InjectedChannelContact>,
    #[serde(default)]
    spec: Vec<InjectedChannelMediaSpec>,
    #[serde(default)]
    files: Vec<InjectedChannelPicture>,
}

#[derive(Debug, Deserialize)]
struct FrontendTipPayload {
    #[serde(default)]
    msg: String,
}

#[derive(Debug, Deserialize)]
struct FrontendErrorPayload {
    #[serde(default)]
    msg: String,
}

#[derive(Default)]
struct WxService {
    config: Mutex<WxConfigFile>,
    tasks: Mutex<HashMap<String, DownloadTask>>,
    captures: Mutex<Vec<CaptureRecord>>,
    seq: AtomicU64,
}

impl WxService {
    fn new(config: WxConfigFile) -> Arc<Self> {
        Arc::new(Self {
            config: Mutex::new(config),
            tasks: Mutex::new(HashMap::new()),
            captures: Mutex::new(Vec::new()),
            seq: AtomicU64::new(now_millis()),
        })
    }

    fn download_root(&self) -> Result<PathBuf> {
        let config = self.config.lock().map_err(|_| anyhow!("配置锁异常"))?;
        let path = PathBuf::from(config.download.dir.clone());
        fs::create_dir_all(&path)
            .with_context(|| format!("创建下载目录失败: {}", path.display()))?;
        Ok(path)
    }

    fn list_tasks(&self, status: Option<&str>) -> Vec<TaskDto> {
        let mut items = self
            .tasks
            .lock()
            .ok()
            .map(|tasks| {
                tasks
                    .values()
                    .filter(|task| {
                        status
                            .filter(|value| !value.is_empty() && *value != "all")
                            .map(|value| task.status.as_str() == value)
                            .unwrap_or(true)
                    })
                    .map(TaskDto::from)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        items
    }

    fn add_capture(&self, capture: CaptureRecord) {
        if let Ok(mut captures) = self.captures.lock() {
            captures.push(capture);
            if captures.len() > CAPTURE_LIMIT {
                let overflow = captures.len() - CAPTURE_LIMIT;
                captures.drain(0..overflow);
            }
        }
    }

    fn list_captures(&self, limit: usize) -> Vec<CaptureRecord> {
        self.captures
            .lock()
            .ok()
            .map(|captures| {
                let mut items = captures.clone();
                items.reverse();
                items.truncate(limit);
                items
            })
            .unwrap_or_default()
    }

    fn latest_capture(&self) -> Option<CaptureRecord> {
        self.captures
            .lock()
            .ok()
            .and_then(|captures| captures.last().cloned())
    }

    fn clear_captures(&self) {
        if let Ok(mut captures) = self.captures.lock() {
            captures.clear();
        }
    }

    fn latest_normalized_capture(&self, kind: &str) -> Option<NormalizedChannelsCapture> {
        self.captures.lock().ok().and_then(|captures| {
            captures
                .iter()
                .rev()
                .find_map(|capture| normalize_capture(capture).filter(|item| item.kind == kind))
        })
    }

    fn normalized_captures(&self, limit: usize) -> Vec<NormalizedChannelsCapture> {
        self.captures
            .lock()
            .ok()
            .map(|captures| {
                let mut seen = HashSet::new();
                let mut items = captures
                    .iter()
                    .rev()
                    .filter_map(normalize_capture)
                    .filter(|item| {
                        let fingerprint = format!(
                            "{}:{}",
                            item.kind,
                            serde_json::to_string(&item.data).unwrap_or_default()
                        );
                        seen.insert(fingerprint)
                    })
                    .collect::<Vec<_>>();
                items.truncate(limit);
                items
            })
            .unwrap_or_default()
    }

    fn task_profile(&self, id: &str) -> Result<(String, String)> {
        let tasks = self.tasks.lock().map_err(|_| anyhow!("任务锁异常"))?;
        let task = tasks.get(id).ok_or_else(|| anyhow!("task not found"))?;
        let path = task
            .target_path
            .parent()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_default();
        Ok((path, task.file_name.clone()))
    }

    fn create_task(self: &Arc<Self>, payload: CreateDownloadTaskPayload) -> Result<String> {
        if payload.url.trim().is_empty() {
            bail!("url 不能为空");
        }
        let id = self.seq.fetch_add(1, Ordering::SeqCst).to_string();
        let root = self.download_root()?;
        let relative_dir = sanitize_relative_dir(&payload.dir)?;
        let target_dir = if relative_dir.is_empty() {
            root.clone()
        } else {
            root.join(&relative_dir)
        };
        fs::create_dir_all(&target_dir)
            .with_context(|| format!("创建目标目录失败: {}", target_dir.display()))?;

        let mut file_name = sanitize_file_name(&payload.filename);
        if file_name.is_empty() {
            file_name = infer_filename_from_url(&payload.url);
        }
        file_name = ensure_extension(file_name);
        let file_name = ensure_unique_name(&target_dir, &file_name);
        let target_path = target_dir.join(&file_name);
        let now = now_millis();

        let task = DownloadTask {
            id: id.clone(),
            url: payload.url.clone(),
            file_name,
            dir: relative_dir,
            target_path,
            status: TaskStatus::Queued,
            downloaded_bytes: 0,
            total_bytes: None,
            decrypt_key: payload.decrypt_key,
            enc_len: payload.enc_len.unwrap_or(DEFAULT_ENC_LEN),
            error: None,
            created_at: now,
            updated_at: now,
            labels: payload.extra,
            handle: None,
        };

        self.tasks
            .lock()
            .map_err(|_| anyhow!("任务锁异常"))?
            .insert(id.clone(), task);
        self.start_task(&id)?;
        Ok(id)
    }

    fn start_task(self: &Arc<Self>, id: &str) -> Result<()> {
        let (url, path, decrypt_key, enc_len) = {
            let mut tasks = self.tasks.lock().map_err(|_| anyhow!("任务锁异常"))?;
            let task = tasks.get_mut(id).ok_or_else(|| anyhow!("task not found"))?;
            if task.handle.is_some() {
                return Ok(());
            }
            task.status = TaskStatus::Downloading;
            task.error = None;
            task.updated_at = now_millis();
            (
                task.url.clone(),
                task.target_path.clone(),
                task.decrypt_key,
                task.enc_len,
            )
        };

        let numeric_id = id.parse::<u64>().unwrap_or_else(|_| now_millis());
        let (handle, rx) = spawn_download(numeric_id, url, path.clone(), 4);
        {
            let mut tasks = self.tasks.lock().map_err(|_| anyhow!("任务锁异常"))?;
            if let Some(task) = tasks.get_mut(id) {
                task.handle = Some(handle.clone());
            }
        }

        let service = Arc::clone(self);
        let task_id = id.to_string();
        thread::spawn(move || {
            while let Ok(event) = rx.recv() {
                match event {
                    DownloadEvent::Started { total_bytes, .. } => {
                        service.update_task(&task_id, |task| {
                            task.status = TaskStatus::Downloading;
                            task.total_bytes = total_bytes;
                            task.updated_at = now_millis();
                        });
                    }
                    DownloadEvent::Progress {
                        downloaded_bytes,
                        total_bytes,
                        ..
                    } => {
                        service.update_task(&task_id, |task| {
                            task.status = TaskStatus::Downloading;
                            task.downloaded_bytes = downloaded_bytes;
                            task.total_bytes = total_bytes;
                            task.updated_at = now_millis();
                        });
                    }
                    DownloadEvent::Paused {
                        downloaded_bytes,
                        total_bytes,
                        ..
                    } => {
                        service.update_task(&task_id, |task| {
                            task.status = TaskStatus::Paused;
                            task.downloaded_bytes = downloaded_bytes;
                            task.total_bytes = total_bytes;
                            task.handle = None;
                            task.updated_at = now_millis();
                        });
                    }
                    DownloadEvent::Completed {
                        path, total_bytes, ..
                    } => {
                        let decrypt_result = if let Some(key) = decrypt_key {
                            decrypt_file(&path, key, enc_len)
                        } else {
                            Ok(())
                        };
                        match decrypt_result {
                            Ok(()) => service.update_task(&task_id, |task| {
                                task.status = TaskStatus::Completed;
                                task.total_bytes = total_bytes.or(task.total_bytes);
                                task.downloaded_bytes = task
                                    .target_path
                                    .metadata()
                                    .map(|meta| meta.len())
                                    .unwrap_or(task.downloaded_bytes);
                                task.handle = None;
                                task.updated_at = now_millis();
                            }),
                            Err(err) => service.update_task(&task_id, |task| {
                                task.status = TaskStatus::Failed;
                                task.error = Some(err.to_string());
                                task.handle = None;
                                task.updated_at = now_millis();
                            }),
                        }
                    }
                    DownloadEvent::Failed { error, .. } => {
                        service.update_task(&task_id, |task| {
                            task.status = TaskStatus::Failed;
                            task.error = Some(error);
                            task.handle = None;
                            task.updated_at = now_millis();
                        });
                    }
                }
            }
        });

        Ok(())
    }

    fn pause_task(&self, id: &str) -> Result<()> {
        let handle = {
            let tasks = self.tasks.lock().map_err(|_| anyhow!("任务锁异常"))?;
            tasks
                .get(id)
                .and_then(|task| task.handle.clone())
                .ok_or_else(|| anyhow!("task not running"))?
        };
        handle.cancel();
        Ok(())
    }

    fn resume_task(self: &Arc<Self>, id: &str) -> Result<()> {
        self.start_task(id)
    }

    fn delete_task(&self, id: &str) -> Result<()> {
        let task = self
            .tasks
            .lock()
            .map_err(|_| anyhow!("任务锁异常"))?
            .remove(id)
            .ok_or_else(|| anyhow!("task not found"))?;
        if let Some(handle) = task.handle {
            handle.cancel();
        }
        let _ = fs::remove_file(&task.target_path);
        let _ = fs::remove_file(task.target_path.with_extension("part"));
        let _ = fs::remove_dir_all(task.target_path.with_extension("parts"));
        Ok(())
    }

    fn clear_tasks(&self) {
        if let Ok(mut tasks) = self.tasks.lock() {
            for task in tasks.values() {
                if let Some(handle) = &task.handle {
                    handle.cancel();
                }
            }
            tasks.clear();
        }
    }

    fn update_task<F>(&self, id: &str, f: F)
    where
        F: FnOnce(&mut DownloadTask),
    {
        if let Ok(mut tasks) = self.tasks.lock() {
            if let Some(task) = tasks.get_mut(id) {
                f(task);
            }
        }
    }
}

struct RuntimeState {
    stop_flag: Option<Arc<AtomicBool>>,
    api_thread: Option<JoinHandle<()>>,
    proxy_thread: Option<JoinHandle<()>>,
    service: Option<Arc<WxService>>,
    proxy_snapshot: Option<MacProxySnapshot>,
    last_error: Option<String>,
    launch_mode: Option<String>,
    verbose_logging: bool,
    asset_tag: String,
}

impl RuntimeState {
    fn set_error(&mut self, message: impl Into<String>) {
        self.last_error = Some(message.into());
    }

    fn clear_error(&mut self) {
        self.last_error = None;
    }
}

static STATE: OnceLock<Mutex<RuntimeState>> = OnceLock::new();

fn state() -> &'static Mutex<RuntimeState> {
    STATE.get_or_init(|| {
        Mutex::new(RuntimeState {
            stop_flag: None,
            api_thread: None,
            proxy_thread: None,
            service: None,
            proxy_snapshot: None,
            last_error: None,
            launch_mode: None,
            verbose_logging: false,
            asset_tag: format!("boot-{}", now_millis()),
        })
    })
}

fn current_asset_tag() -> String {
    state()
        .lock()
        .map(|guard| guard.asset_tag.clone())
        .unwrap_or_else(|_| format!("fallback-{}", now_millis()))
}

fn verbose_logging_enabled() -> bool {
    state()
        .lock()
        .map(|guard| guard.verbose_logging)
        .unwrap_or(false)
}

pub fn set_verbose_logging(enabled: bool) {
    if let Ok(mut guard) = state().lock() {
        guard.verbose_logging = enabled;
    }
    proxy_log(&format!(
        "verbose log mode {}",
        if enabled { "enabled" } else { "disabled" }
    ));
}

fn injection_enabled() -> bool {
    true
}

pub fn runtime_dir() -> PathBuf {
    crate::platform::app_support_dir().join("wx_channels_download")
}

pub fn config_path() -> PathBuf {
    runtime_dir().join("config.yaml")
}

pub fn log_path() -> PathBuf {
    runtime_dir().join("app.log")
}

pub fn bootstrap_log_path() -> PathBuf {
    runtime_dir().join("gpui-backend.log")
}

pub fn ca_cert_path() -> PathBuf {
    runtime_dir().join("mitm_ca.cer")
}

pub fn ca_key_path() -> PathBuf {
    runtime_dir().join("mitm_ca.key")
}

fn load_config() -> Result<WxConfigFile> {
    let path = config_path();
    let raw =
        fs::read_to_string(&path).with_context(|| format!("读取配置失败: {}", path.display()))?;
    serde_yaml::from_str(&raw).with_context(|| format!("解析 YAML 配置失败: {}", path.display()))
}

fn save_config(config: &WxConfigFile) -> Result<PathBuf> {
    let root = runtime_dir();
    fs::create_dir_all(&root).with_context(|| format!("创建运行目录失败: {}", root.display()))?;
    let path = config_path();
    let raw = serde_yaml::to_string(config).context("序列化配置失败")?;
    fs::write(&path, raw).with_context(|| format!("写入配置失败: {}", path.display()))?;
    Ok(path)
}

pub fn ensure_config(download_dir: &str) -> Result<PathBuf> {
    let mut config = if config_path().exists() {
        load_config().unwrap_or_default()
    } else {
        WxConfigFile::default()
    };
    config.download.dir = download_dir.to_string();
    config.api.hostname = "127.0.0.1".to_string();
    config.api.port = 2022;
    config.proxy.hostname = "127.0.0.1".to_string();
    config.proxy.port = 2023;
    save_config(&config)
}

fn ensure_ca_files() -> Result<(PathBuf, PathBuf)> {
    let cert_path = ca_cert_path();
    let key_path = ca_key_path();
    if cert_path.exists() && key_path.exists() {
        return Ok((cert_path, key_path));
    }

    let mut params = RcCertificateParams::new(Vec::new()).context("初始化 CA 证书参数失败")?;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(DnType::OrganizationName, "VideoUnbox");
    params
        .distinguished_name
        .push(DnType::CommonName, "VideoUnbox MITM Root");
    params.key_usages.push(KeyUsagePurpose::DigitalSignature);
    params.key_usages.push(KeyUsagePurpose::KeyCertSign);
    params.key_usages.push(KeyUsagePurpose::CrlSign);

    let key_pair = RcKeyPair::generate().context("生成 CA 私钥失败")?;
    let cert = params
        .self_signed(&key_pair)
        .context("生成 CA 根证书失败")?;
    if let Some(parent) = cert_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&cert_path, cert.pem())
        .with_context(|| format!("写入证书失败: {}", cert_path.display()))?;
    fs::write(&key_path, key_pair.serialize_pem())
        .with_context(|| format!("写入私钥失败: {}", key_path.display()))?;
    Ok((cert_path, key_path))
}

fn load_ca_authority() -> Result<RcgenAuthority> {
    let (cert_path, key_path) = ensure_ca_files()?;
    let cert_pem = fs::read_to_string(&cert_path)
        .with_context(|| format!("读取 CA 证书失败: {}", cert_path.display()))?;
    let key_pem = fs::read_to_string(&key_path)
        .with_context(|| format!("读取 CA 私钥失败: {}", key_path.display()))?;
    let key_pair = RcKeyPair::from_pem(&key_pem).context("解析 CA 私钥失败")?;
    let issuer = Issuer::from_ca_cert_pem(&cert_pem, key_pair).context("解析 CA 证书失败")?;
    Ok(RcgenAuthority::new(
        issuer,
        1_000,
        aws_lc_rs::default_provider(),
    ))
}

#[cfg(target_os = "macos")]
fn run_command_capture(program: &str, args: &[&str]) -> Result<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("执行命令失败: {} {:?}", program, args))?;
    if !output.status.success() {
        bail!(
            "命令执行失败: {} {:?}: {}",
            program,
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(target_os = "macos")]
fn shell_escape_single(input: &str) -> String {
    input.replace('\'', "'\"'\"'")
}

#[cfg(target_os = "macos")]
fn run_privileged_shell(command: &str) -> Result<String> {
    let escaped = command.replace('\\', "\\\\").replace('"', "\\\"");
    let output = std::process::Command::new("osascript")
        .args([
            "-e",
            &format!(
                "do shell script \"{}\" with administrator privileges",
                escaped
            ),
        ])
        .output()
        .context("调用管理员授权失败")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(target_os = "macos")]
#[derive(Clone, Debug)]
struct MacProxyConfig {
    enabled: bool,
    server: String,
    port: String,
}

#[cfg(target_os = "macos")]
#[derive(Clone, Debug)]
struct MacProxySnapshot {
    service: String,
    web: MacProxyConfig,
    secure: MacProxyConfig,
    auto: MacAutoProxyConfig,
}

#[cfg(not(target_os = "macos"))]
#[derive(Clone, Debug)]
struct MacProxySnapshot;

#[cfg(target_os = "macos")]
#[derive(Clone, Debug)]
struct MacAutoProxyConfig {
    enabled: bool,
    url: String,
}

#[cfg(target_os = "macos")]
fn active_network_service() -> Result<String> {
    let ports_output = run_command_capture("networksetup", &["-listallhardwareports"])?;
    let scutil_output = run_command_capture("scutil", &["--nwi"])?;
    let active_device = scutil_output
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("Network interfaces: ")
                .map(|v| v.split(',').next().unwrap_or("").trim().to_string())
        })
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("未找到活跃网络设备"))?;

    let mut current_port = String::new();
    for line in ports_output.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("Hardware Port: ") {
            current_port = v.to_string();
        } else if let Some(v) = line.strip_prefix("Device: ") {
            if v == active_device && !current_port.is_empty() {
                return Ok(current_port.clone());
            }
        }
    }
    Ok("Wi-Fi".to_string())
}

#[cfg(target_os = "macos")]
fn read_proxy_config(service: &str, secure: bool) -> Result<MacProxyConfig> {
    let cmd = if secure {
        "-getsecurewebproxy"
    } else {
        "-getwebproxy"
    };
    let output = run_command_capture("networksetup", &[cmd, service])?;
    let mut enabled = false;
    let mut server = String::new();
    let mut port = String::new();
    for line in output.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("Enabled: ") {
            enabled = v.eq_ignore_ascii_case("yes");
        } else if let Some(v) = line.strip_prefix("Server: ") {
            server = v.to_string();
        } else if let Some(v) = line.strip_prefix("Port: ") {
            port = v.to_string();
        }
    }
    Ok(MacProxyConfig {
        enabled,
        server,
        port,
    })
}

#[cfg(target_os = "macos")]
fn read_auto_proxy_config(service: &str) -> Result<MacAutoProxyConfig> {
    let output = run_command_capture("networksetup", &["-getautoproxyurl", service])?;
    let mut enabled = false;
    let mut url = String::new();
    for line in output.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("Enabled: ") {
            enabled = v.eq_ignore_ascii_case("yes");
        } else if let Some(v) = line.strip_prefix("URL: ") {
            url = v.to_string();
        }
    }
    Ok(MacAutoProxyConfig { enabled, url })
}

fn pac_url() -> String {
    format!("http://{API_ADDR}/proxy.pac")
}

fn pac_script() -> String {
    format!(
        r#"function FindProxyForURL(url, host) {{
  host = String(host || "").toLowerCase();
  if (
    shExpMatch(host, "channels.weixin.qq.com") ||
    shExpMatch(host, "res.wx.qq.com") ||
    shExpMatch(host, "localapi.weixin.qq.com") ||
    shExpMatch(host, "remoteapi.weixin.qq.com") ||
    shExpMatch(host, "official.weixin.qq.com") ||
    shExpMatch(host, "finder.video.qq.com") ||
    dnsDomainIs(host, ".video.qq.com")
  ) {{
    return "PROXY 127.0.0.1:2023; DIRECT";
  }}
  return "DIRECT";
}}"#
    )
}

#[cfg(target_os = "macos")]
fn capture_current_proxy_snapshot() -> Result<MacProxySnapshot> {
    let service = active_network_service()?;
    Ok(MacProxySnapshot {
        service: service.clone(),
        web: read_proxy_config(&service, false)?,
        secure: read_proxy_config(&service, true)?,
        auto: read_auto_proxy_config(&service)?,
    })
}

#[cfg(target_os = "macos")]
fn apply_proxy_snapshot(snapshot: &MacProxySnapshot) -> Result<()> {
    let service_esc = shell_escape_single(&snapshot.service);
    if snapshot.web.enabled {
        run_privileged_shell(&format!(
            "networksetup -setwebproxy '{}' '{}' {}",
            service_esc,
            shell_escape_single(&snapshot.web.server),
            snapshot.web.port
        ))?;
    } else {
        run_privileged_shell(&format!(
            "networksetup -setwebproxystate '{}' off",
            service_esc
        ))?;
    }
    if snapshot.secure.enabled {
        run_privileged_shell(&format!(
            "networksetup -setsecurewebproxy '{}' '{}' {}",
            service_esc,
            shell_escape_single(&snapshot.secure.server),
            snapshot.secure.port
        ))?;
    } else {
        run_privileged_shell(&format!(
            "networksetup -setsecurewebproxystate '{}' off",
            service_esc
        ))?;
    }
    if snapshot.auto.enabled && !snapshot.auto.url.is_empty() {
        run_privileged_shell(&format!(
            "networksetup -setautoproxyurl '{}' '{}'",
            service_esc,
            shell_escape_single(&snapshot.auto.url)
        ))?;
        run_privileged_shell(&format!(
            "networksetup -setautoproxystate '{}' on",
            service_esc
        ))?;
    } else {
        run_privileged_shell(&format!(
            "networksetup -setautoproxystate '{}' off",
            service_esc
        ))?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn configure_system_proxy() -> Result<()> {
    let service = active_network_service()?;
    let service_esc = shell_escape_single(&service);
    let pac_url = pac_url();
    run_privileged_shell(&format!(
        "networksetup -setwebproxystate '{}' off && \
         networksetup -setsecurewebproxystate '{}' off && \
         networksetup -setautoproxyurl '{}' '{}' && \
         networksetup -setautoproxystate '{}' on",
        service_esc,
        service_esc,
        service_esc,
        shell_escape_single(&pac_url),
        service_esc
    ))?;
    let web = read_proxy_config(&service, false)?;
    let secure = read_proxy_config(&service, true)?;
    let auto = read_auto_proxy_config(&service)?;
    if web.enabled || secure.enabled || !auto.enabled || auto.url != pac_url {
        bail!(
            "系统 PAC 代理未成功切换到 {}，当前 HTTP={}://{}:{} HTTPS={}://{}:{} AUTO={} {}",
            pac_url,
            if web.enabled { "on" } else { "off" },
            web.server,
            web.port,
            if secure.enabled { "on" } else { "off" },
            secure.server,
            secure.port,
            if auto.enabled { "on" } else { "off" },
            auto.url
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn disable_system_proxy() -> Result<()> {
    let service = active_network_service().unwrap_or_else(|_| "Wi-Fi".to_string());
    let service_esc = shell_escape_single(&service);
    run_privileged_shell(&format!(
        "networksetup -setwebproxystate '{}' off && \
         networksetup -setsecurewebproxystate '{}' off && \
         networksetup -setautoproxystate '{}' off",
        service_esc, service_esc, service_esc
    ))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn win_inet_settings_key() -> Result<winreg::RegKey> {
    use winreg::enums::*;
    let hkcu = winreg::RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) =
        hkcu.create_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")?;
    Ok(key)
}

#[cfg(target_os = "windows")]
fn win_notify_proxy_change() {
    #[allow(non_snake_case)]
    unsafe {
        #[link(name = "wininet")]
        extern "system" {
            fn InternetSetOptionA(
                h: *mut std::ffi::c_void,
                opt: u32,
                buf: *mut std::ffi::c_void,
                len: u32,
            ) -> i32;
        }
        const INTERNET_OPTION_SETTINGS_CHANGED: u32 = 39;
        const INTERNET_OPTION_REFRESH: u32 = 37;
        InternetSetOptionA(
            std::ptr::null_mut(),
            INTERNET_OPTION_SETTINGS_CHANGED,
            std::ptr::null_mut(),
            0,
        );
        InternetSetOptionA(
            std::ptr::null_mut(),
            INTERNET_OPTION_REFRESH,
            std::ptr::null_mut(),
            0,
        );
    }
}

#[cfg(target_os = "windows")]
fn capture_current_proxy_snapshot() -> Result<MacProxySnapshot> {
    Ok(MacProxySnapshot)
}

#[cfg(target_os = "windows")]
fn apply_proxy_snapshot(_snapshot: &MacProxySnapshot) -> Result<()> {
    disable_system_proxy()
}

#[cfg(target_os = "windows")]
fn configure_system_proxy() -> Result<()> {
    let key = win_inet_settings_key()?;
    key.set_value("AutoConfigURL", &pac_url())?;
    key.set_value("ProxyEnable", &0u32)?;
    win_notify_proxy_change();
    Ok(())
}

#[cfg(target_os = "windows")]
fn disable_system_proxy() -> Result<()> {
    let key = win_inet_settings_key()?;
    key.set_value("ProxyEnable", &0u32)?;
    let _ = key.delete_value("AutoConfigURL");
    win_notify_proxy_change();
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn capture_current_proxy_snapshot() -> Result<MacProxySnapshot> {
    Ok(MacProxySnapshot)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn apply_proxy_snapshot(_snapshot: &MacProxySnapshot) -> Result<()> {
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn configure_system_proxy() -> Result<()> {
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn disable_system_proxy() -> Result<()> {
    Ok(())
}

#[cfg(target_os = "macos")]
fn is_ca_installed() -> bool {
    let output = std::process::Command::new("security")
        .args(["find-certificate", "-a", "-c", "VideoUnbox MITM Root"])
        .output();
    output
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn is_ca_trusted() -> bool {
    let cert = ca_cert_path();
    std::process::Command::new("security")
        .args([
            "verify-cert",
            "-c",
            cert.to_string_lossy().as_ref(),
            "-p",
            "ssl",
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn cert_status_detail() -> (bool, String) {
    let installed = is_ca_installed();
    let trusted = is_ca_trusted();
    let detail = if !installed {
        "未检测到 “VideoUnbox MITM Root” 证书".to_string()
    } else if trusted {
        "已检测到并验证为受信任根证书".to_string()
    } else {
        "已找到证书，但 security verify-cert 显示 NOT_TRUSTED；请在“钥匙串访问”里把该证书设为“始终信任”".to_string()
    };
    (trusted, detail)
}

#[cfg(target_os = "windows")]
fn is_ca_installed() -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let output = std::process::Command::new("certutil")
        .args(["-store", "Root", "VideoUnbox MITM Root"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    output
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn is_ca_installed() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn is_ca_trusted() -> bool {
    is_ca_installed()
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn is_ca_trusted() -> bool {
    false
}

#[cfg(target_os = "windows")]
pub fn install_ca_cert_windows() -> Result<()> {
    let cert = ca_cert_path();
    if !cert.exists() {
        bail!("证书文件不存在，请先启动后端服务以生成证书");
    }
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let ps_cmd = format!(
        "Start-Process certutil -ArgumentList '-addstore','Root','\"{}\"' -Verb RunAs -Wait",
        cert.to_string_lossy()
    );
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps_cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("启动证书安装进程失败")?;
    if !output.status.success() {
        bail!("证书安装失败：{}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn install_ca_cert_windows() -> Result<()> {
    bail!("当前平台不支持 Windows 证书安装")
}

#[cfg(target_os = "windows")]
fn cert_status_detail() -> (bool, String) {
    let installed = is_ca_installed();
    let detail = if installed {
        "已安装到 Windows 受信任根证书颁发机构".to_string()
    } else {
        let cert = ca_cert_path();
        if cert.exists() {
            format!(
                "证书文件已生成但未安装，请以管理员身份运行以下命令安装：\ncertutil -addstore Root \"{}\"",
                cert.display()
            )
        } else {
            "证书文件尚未生成，请先启动后端服务".to_string()
        }
    };
    (installed, detail)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn cert_status_detail() -> (bool, String) {
    (false, "当前平台未实现证书状态检测".to_string())
}

#[cfg(target_os = "macos")]
fn proxy_status() -> (bool, String) {
    let service = match active_network_service() {
        Ok(v) => v,
        Err(err) => return (false, format!("未找到活动网络服务：{err}")),
    };
    let web = match read_proxy_config(&service, false) {
        Ok(v) => v,
        Err(err) => return (false, format!("{service} 的 HTTP 代理读取失败：{err}")),
    };
    let secure = match read_proxy_config(&service, true) {
        Ok(v) => v,
        Err(err) => return (false, format!("{service} 的 HTTPS 代理读取失败：{err}")),
    };
    let auto = match read_auto_proxy_config(&service) {
        Ok(v) => v,
        Err(err) => return (false, format!("{service} 的 Auto Proxy 读取失败：{err}")),
    };
    let pac_configured = !web.enabled && !secure.enabled && auto.enabled && auto.url == pac_url();
    let manual_http_configured = web.enabled && web.server == "127.0.0.1" && web.port == "2023";
    let manual_https_configured =
        secure.enabled && secure.server == "127.0.0.1" && secure.port == "2023";
    let configured = pac_configured || manual_http_configured || manual_https_configured;
    let describe = |name: &str, proxy: &MacProxyConfig| -> String {
        if proxy.enabled {
            format!("{name} {}:{}", proxy.server, proxy.port)
        } else {
            format!("{name} 已关闭")
        }
    };
    (
        configured,
        format!(
            "{} · {} · {} · Auto {}",
            service,
            describe("HTTP", &web),
            describe("HTTPS", &secure),
            if auto.enabled {
                auto.url
            } else {
                "已关闭".to_string()
            }
        ),
    )
}

#[cfg(target_os = "windows")]
fn proxy_status() -> (bool, String) {
    let key = match win_inet_settings_key() {
        Ok(k) => k,
        Err(e) => return (false, format!("读取注册表失败：{e}")),
    };
    let pac: String = key.get_value("AutoConfigURL").unwrap_or_default();
    let proxy_enable: u32 = key.get_value("ProxyEnable").unwrap_or(0);
    let proxy_server: String = key.get_value("ProxyServer").unwrap_or_default();
    let expected_pac = pac_url();
    if pac == expected_pac {
        return (true, format!("PAC 自动代理已配置：{pac}"));
    }
    if proxy_enable == 1 && proxy_server.contains("2023") {
        return (true, format!("手动代理已配置：{proxy_server}"));
    }
    (
        false,
        format!(
            "代理未配置 · ProxyEnable={proxy_enable} · PAC={}",
            if pac.is_empty() { "无" } else { &pac }
        ),
    )
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn proxy_status() -> (bool, String) {
    (false, "当前平台未实现系统代理状态检测".to_string())
}

fn cached_status_snapshot() -> (bool, bool, String, bool, String) {
    static CACHE: OnceLock<Mutex<Option<(bool, bool, String, bool, String)>>> = OnceLock::new();
    static LAST_CHECK: AtomicU64 = AtomicU64::new(0);
    static CHECKING: AtomicBool = AtomicBool::new(false);

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let last = LAST_CHECK.load(Ordering::Relaxed);

    if now.saturating_sub(last) >= 5 && !CHECKING.swap(true, Ordering::Relaxed) {
        thread::spawn(move || {
            let cert_installed = is_ca_installed();
            let cert_trusted = is_ca_trusted();
            let (_, cert_detail) = cert_status_detail();
            let (proxy_configured, proxy_detail) = proxy_status();
            let cache = CACHE.get_or_init(|| Mutex::new(None));
            if let Ok(mut guard) = cache.lock() {
                *guard = Some((
                    cert_installed,
                    cert_trusted,
                    cert_detail,
                    proxy_configured,
                    proxy_detail,
                ));
            }
            LAST_CHECK.store(now, Ordering::Relaxed);
            CHECKING.store(false, Ordering::Relaxed);
        });
    }

    CACHE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
        .unwrap_or_else(|| {
            (
                false,
                false,
                "正在检测…".to_string(),
                false,
                "正在检测…".to_string(),
            )
        })
}

fn local_port_available(addr: &str) -> bool {
    TcpListener::bind(addr).is_ok()
}

fn open_log(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    File::options()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("打开日志文件失败: {}", path.display()))
}

fn append_log(path: &Path, message: &str) {
    if let Ok(mut file) = open_log(path) {
        let _ = writeln!(file, "{} {}", now_millis(), message);
    }
}

#[derive(Clone)]
struct AppLogWriter;

struct AppLogGuard(File);

impl<'a> MakeWriter<'a> for AppLogWriter {
    type Writer = AppLogGuard;

    fn make_writer(&'a self) -> Self::Writer {
        let file = open_log(&log_path()).unwrap_or_else(|_| {
            File::options()
                .create(true)
                .append(true)
                .open("/tmp/videounbox-app.log")
                .expect("fallback log file should be writable")
        });
        AppLogGuard(file)
    }
}

impl Write for AppLogGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn proxy_log(message: &str) {
    append_log(&log_path(), message);
}

fn proxy_log_verbose<F>(builder: F)
where
    F: FnOnce() -> String,
{
    if verbose_logging_enabled() {
        proxy_log(&builder());
    }
}

fn init_tracing_logging() {
    static TRACE_INIT: OnceLock<()> = OnceLock::new();
    TRACE_INIT.get_or_init(|| {
        let _ = tracing_subscriber::fmt()
            .with_writer(AppLogWriter)
            .with_ansi(false)
            .with_target(false)
            .try_init();
    });
}

fn api_reachable() -> bool {
    Client::builder()
        .connect_timeout(Duration::from_millis(600))
        .timeout(Duration::from_millis(1200))
        .build()
        .ok()
        .and_then(|client| {
            client
                .get(format!("http://{}/api/status", API_ADDR))
                .send()
                .ok()
                .filter(|resp| resp.status().is_success())
        })
        .is_some()
}

pub fn start(download_dir: &str) -> Result<()> {
    let outcome: Result<()> = (|| {
        init_tracing_logging();
        if api_reachable() {
            return Ok(());
        }
        if !local_port_available(API_ADDR) {
            bail!("{} 已被占用，请先释放端口后再启动", API_ADDR);
        }
        if !local_port_available(PROXY_ADDR) {
            bail!("{} 已被占用，请先释放端口后再启动", PROXY_ADDR);
        }

        ensure_config(download_dir)?;
        let _ = ensure_ca_files()?;
        proxy_log(&format!(
            "startup environment: cert={} ; proxy={}",
            cert_status_detail().1,
            proxy_status().1
        ));
        let config = load_config()?;
        let service = WxService::new(config);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let asset_tag = format!("{}-{}", env!("CARGO_PKG_VERSION"), now_millis());
        let proxy_snapshot = capture_current_proxy_snapshot()
            .context("读取当前系统代理配置失败，无法启用自动代理")?;

        append_log(&bootstrap_log_path(), "launch native rust backend");
        proxy_log(&format!("asset cache-busting tag={asset_tag}"));

        let api_service = Arc::clone(&service);
        let api_stop = Arc::clone(&stop_flag);
        let api_thread = thread::spawn(move || {
            if let Err(err) = run_api_server(api_service, api_stop) {
                append_log(&log_path(), &format!("api server error: {err}"));
            }
        });

        let proxy_service = Arc::clone(&service);
        let proxy_stop = Arc::clone(&stop_flag);
        let proxy_thread = thread::spawn(move || {
            if let Err(err) = run_proxy_server(proxy_service, proxy_stop) {
                append_log(&log_path(), &format!("proxy server error: {err}"));
            }
        });

        thread::sleep(Duration::from_millis(250));
        if !api_reachable() {
            stop_flag.store(true, Ordering::SeqCst);
            let _ = api_thread.join();
            let _ = proxy_thread.join();
            bail!("后端服务未能成功启动，自动代理未生效");
        }
        if let Err(err) = configure_system_proxy() {
            stop_flag.store(true, Ordering::SeqCst);
            let _ = api_thread.join();
            let _ = proxy_thread.join();
            let _ = apply_proxy_snapshot(&proxy_snapshot);
            return Err(err.context("自动配置系统代理失败"));
        }

        let mut guard = state().lock().map_err(|_| anyhow!("获取后端状态锁失败"))?;
        guard.stop_flag = Some(stop_flag);
        guard.api_thread = Some(api_thread);
        guard.proxy_thread = Some(proxy_thread);
        guard.service = Some(service);
        guard.proxy_snapshot = Some(proxy_snapshot);
        guard.launch_mode = Some("native rust (in-process)".to_string());
        guard.asset_tag = asset_tag;
        guard.clear_error();
        Ok(())
    })();

    if let Err(err) = &outcome {
        proxy_log(&format!("backend start failed: {err}"));
        if let Ok(mut guard) = state().lock() {
            guard.set_error(err.to_string());
        }
    }
    outcome
}

pub fn stop() -> Result<()> {
    let outcome: Result<()> = (|| {
        let mut guard = state().lock().map_err(|_| anyhow!("获取后端状态锁失败"))?;
        if let Some(flag) = &guard.stop_flag {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(service) = &guard.service {
            service.clear_tasks();
        }
        if let Some(handle) = guard.api_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = guard.proxy_thread.take() {
            let _ = handle.join();
        }
        guard.stop_flag = None;
        guard.service = None;
        let _ = guard.proxy_snapshot.take();
        guard.clear_error();
        append_log(&bootstrap_log_path(), "stop native rust backend");
        Ok(())
    })();

    if let Err(err) = &outcome {
        proxy_log(&format!("backend stop failed: {err}"));
        if let Ok(mut guard) = state().lock() {
            guard.set_error(err.to_string());
        }
    }
    outcome
}

pub fn snapshot() -> BackendSnapshot {
    let runtime_dir = runtime_dir();
    let config_path = config_path();
    let ca_cert_file = ca_cert_path();
    let log_path = log_path();
    let bootstrap_log_path = bootstrap_log_path();
    let (running, launch_mode, verbose_logging, injection_enabled, last_error, capture_preview) =
        match state().lock() {
            Ok(guard) => (
                api_reachable(),
                guard.launch_mode.clone(),
                guard.verbose_logging,
                true,
                guard.last_error.clone(),
                guard
                    .service
                    .as_ref()
                    .map(|service| service.normalized_captures(8))
                    .unwrap_or_default(),
            ),
            Err(_) => (
                api_reachable(),
                None,
                false,
                false,
                Some("后端状态锁异常".to_string()),
                Vec::new(),
            ),
        };
    let (cert_installed, cert_trusted, cert_status_detail, proxy_configured, proxy_status_detail) =
        cached_status_snapshot();

    BackendSnapshot {
        running,
        runtime_dir,
        config_path,
        ca_cert_path: ca_cert_file.clone(),
        log_path,
        bootstrap_log_path,
        api_addr: API_ADDR.to_string(),
        proxy_addr: PROXY_ADDR.to_string(),
        launch_mode,
        verbose_logging,
        injection_enabled,
        cert_installed,
        cert_trusted,
        proxy_configured,
        cert_status_detail,
        proxy_status_detail,
        capture_preview,
        tooling_hint: format!(
            "当前运行的是原生 Rust 内嵌服务；启动后会自动把系统 PAC 代理切到 {}，视频号页面与视频 CDN（含 finder.video.qq.com / *.video.qq.com）都会强制走 127.0.0.1:2023。停止后端后不会自动关闭代理，请提醒用户手动关闭系统代理；若想减少重复输入密码，建议直接以管理员身份启动应用。根证书位于 {}",
            pac_url(),
            ca_cert_file.display()
        ),
        last_error,
    }
}

fn current_service() -> Option<Arc<WxService>> {
    state().lock().ok().and_then(|guard| guard.service.clone())
}

pub fn list_channels_captures(limit: usize) -> Vec<NormalizedChannelsCapture> {
    current_service()
        .map(|service| service.normalized_captures(limit))
        .unwrap_or_default()
}

pub fn channel_download_assets(capture: &NormalizedChannelsCapture) -> Vec<WxDownloadAsset> {
    capture
        .request
        .as_ref()
        .or_else(|| capture.data.get("feed"))
        .and_then(download_assets_from_value)
        .unwrap_or_default()
}

pub fn decrypt_download_file(path: &Path, key: u64, enc_len: u32) -> Result<()> {
    decrypt_file(path, key, enc_len)
}

fn run_api_server(service: Arc<WxService>, stop: Arc<AtomicBool>) -> Result<()> {
    let server = Server::http(API_ADDR).map_err(|err| anyhow!(err.to_string()))?;
    append_log(&log_path(), &format!("native api listening on {API_ADDR}"));
    while !stop.load(Ordering::SeqCst) {
        match server.recv_timeout(Duration::from_millis(200)) {
            Ok(Some(request)) => handle_api_request(request, &service),
            Ok(None) => {}
            Err(err) => return Err(anyhow!(err.to_string())),
        }
    }
    Ok(())
}

#[derive(Clone)]
struct CaptureProxyHandler {
    service: Arc<WxService>,
    current: Option<CaptureDraft>,
}

impl CaptureProxyHandler {
    fn new(service: Arc<WxService>) -> Self {
        Self {
            service,
            current: None,
        }
    }
}

const MINIMAL_CHANNELS_INJECT_SCRIPT: &str = r#"<script>
var WXE;
var WXU;
(() => {
  if (window.__videounbox_capture_installed__) return;
  window.__videounbox_capture_installed__ = true;

  const postJson = (path, payload) => {
    fetch(path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(payload),
      keepalive: true,
      credentials: "same-origin",
    }).catch(() => {});
  };
  const postCapture = (payload) => postJson("/__wx_channels_api/capture", payload);
  const postProfile = (profile) => {
    if (profile) postJson("/__wx_channels_api/profile", profile);
  };
  const postError = (msg) => {
    if (msg) postJson("/__wx_channels_api/error", { msg: String(msg) });
  };
  const safeStringify = (value) => {
    try { return JSON.stringify(value); } catch (_) { return "null"; }
  };
  const createBus = () => {
    const listeners = new Map();
    return {
      on(name, fn) {
        if (!listeners.has(name)) listeners.set(name, new Set());
        listeners.get(name).add(fn);
      },
      off(name, fn) {
        const set = listeners.get(name);
        if (set) set.delete(fn);
      },
      emit(name, payload) {
        const set = listeners.get(name);
        if (!set) return;
        [...set].forEach((fn) => {
          try { fn(payload); } catch (err) { postError(err && err.stack ? err.stack : err); }
        });
      },
    };
  };
  const bus = createBus();
  const Events = {
    DOMContentLoaded: "DOMContentLoaded",
    DOMContentBeforeUnLoaded: "DOMContentBeforeUnLoaded",
    WindowLoaded: "WindowLoaded",
    WindowUnLoaded: "WindowUnLoaded",
    OfficialAccountRefresh: "OfficialAccountRefresh",
    APILoaded: "APILoaded",
    UtilsLoaded: "UtilsLoaded",
    Init: "Init",
    PCFlowLoaded: "PCFlowLoaded",
    RecommendFeedsLoaded: "RecommendFeedsLoaded",
    InteractionedFeedsLoaded: "InteractionedFeedsLoaded",
    LiveUserFeedsLoaded: "LiveUserFeedsLoaded",
    UserFeedsLoaded: "UserFeedsLoaded",
    GotoNextFeed: "GotoNextFeed",
    GotoPrevFeed: "GotoPrevFeed",
    HomeFeedChanged: "HomeFeedChanged",
    FeedProfileLoaded: "OnFeedProfileLoaded",
    LiveProfileLoaded: "OnLiveProfileLoaded",
    JoinLive: "JoinLive",
    Feed: "Feed",
  };
  const on = (event) => (handler) => {
    bus.on(event, handler);
    return () => bus.off(event, handler);
  };
  const feedStore = {
    apiMethods: {},
    utilsMethods: {},
    latestKind: "",
    latestList: [],
    lastProfileId: "",
    lastSlideIndex: -1,
  };

  WXE = {
    Events,
    emit(event, payload) { emitAndCapture(event, payload); },
    onDOMContentLoaded: on(Events.DOMContentLoaded),
    onDOMContentBeforeUnLoaded: on(Events.DOMContentBeforeUnLoaded),
    onWindowLoaded: on(Events.WindowLoaded),
    onWindowUnLoaded: on(Events.WindowUnLoaded),
    onAPILoaded: on(Events.APILoaded),
    onUtilsLoaded: on(Events.UtilsLoaded),
    onInit: on(Events.Init),
    onPCFlowLoaded: on(Events.PCFlowLoaded),
    onRecommendFeedsLoaded: on(Events.RecommendFeedsLoaded),
    onInteractionedFeedsLoaded: on(Events.InteractionedFeedsLoaded),
    onLiveUserFeedsLoaded: on(Events.LiveUserFeedsLoaded),
    onUserFeedsLoaded: on(Events.UserFeedsLoaded),
    onGotoNextFeed: on(Events.GotoNextFeed),
    onGotoPrevFeed: on(Events.GotoPrevFeed),
    onHomeFeedChanged: on(Events.HomeFeedChanged),
    onFetchFeedProfile: on(Events.FeedProfileLoaded),
    onFetchLiveProfile: on(Events.LiveProfileLoaded),
    onJoinLive: on(Events.JoinLive),
    onFeed: on(Events.Feed),
  };
  
  const wrapHook = (kind, requestBody, responseBody) => {
    postCapture({
      url: new URL(`/__wx_channels_hook/${kind}`, location.origin).toString(),
      method: "HOOK",
      status: 200,
      request_body: typeof requestBody === "string" ? requestBody : safeStringify(requestBody ?? {}),
      response_body: typeof responseBody === "string" ? responseBody : safeStringify(responseBody),
    });
  };

  const formatFeed = (feed) => {
    try {
      if (!feed) return null;
      if (feed.liveInfo) {
        return {
          ...feed,
          type: "live",
          title: feed.description || feed.liveDescription || "直播",
          url: (feed.liveInfo && feed.liveInfo.streamUrl) || "",
          cover_url: (() => {
            if (feed.anchorContact) return feed.anchorContact.liveCoverImgUrl || "";
            if (feed.objectDesc && feed.objectDesc.media && feed.objectDesc.media[0]) return feed.objectDesc.media[0].coverUrl || "";
            return "";
          })(),
          contact: (() => {
            if (feed.anchorContact) {
              return {
                id: feed.anchorContact.username || "",
                avatar_url: feed.anchorContact.headUrl || "",
                nickname: feed.anchorContact.nickname || "",
              };
            }
            return {
              id: ((feed.contact || {}).username || ""),
              nickname: ((feed.contact || {}).nickname || ""),
              avatar_url: ((feed.contact || {}).headUrl || ""),
            };
          })(),
        };
      }
      if (!feed.objectDesc) return null;
      const type = feed.objectDesc.mediaType;
      if (type === 9) return null;
      const media = ((feed.objectDesc.media || [])[0]) || {};
      if (type === 2) {
        return {
          ...feed,
          type: "picture",
          id: feed.id || "",
          nonce_id: feed.objectNonceId || "",
          cover_url: media.coverUrl || "",
          title: feed.objectDesc.description || "",
          files: feed.objectDesc.media || [],
          url: "",
          key: 0,
          spec: [],
          contact: {
            id: ((feed.contact || {}).username || ""),
            avatar_url: ((feed.contact || {}).headUrl || ""),
            nickname: ((feed.contact || {}).nickname || ""),
          },
        };
      }
      if (type === 4) {
        return {
          ...feed,
          type: "media",
          id: feed.id || "",
          nonce_id: feed.objectNonceId || "",
          title: feed.objectDesc.description || "",
          url: `${media.url || ""}${media.urlToken || ""}`,
          key: media.decodeKey || 0,
          cover_url: media.coverUrl || "",
          createtime: feed.createtime || 0,
          spec: media.spec || [],
          size: media.fileSize || 0,
          duration: media.videoPlayLen || 0,
          contact: {
            id: ((feed.contact || {}).username || ""),
            avatar_url: ((feed.contact || {}).headUrl || ""),
            nickname: ((feed.contact || {}).nickname || ""),
          },
        };
      }
    } catch (err) {
      postError(err && err.stack ? err.stack : err);
    }
    return null;
  };

  const publishProfile = (profile, reason) => {
    if (!profile) return;
    const dedupeKey = `${profile.type || ""}:${profile.id || profile.nonce_id || profile.url || ""}`;
    if (dedupeKey && dedupeKey === feedStore.lastProfileId) return;
    feedStore.lastProfileId = dedupeKey;
    postProfile(profile);
    wrapHook(`profile_from_${reason || "unknown"}`, "", profile);
  };

  const set_feed = (feed) => {
    const profile = formatFeed(feed);
    if (!profile) return null;
    publishProfile(profile, "set_feed");
    bus.emit(Events.Feed, profile);
    return profile;
  };

  const set_live_feed = (feed) => {
    const profile = formatFeed(feed);
    if (!profile) return null;
    publishProfile(profile, "set_live_feed");
    bus.emit(Events.Feed, profile);
    return profile;
  };

  const rememberFeedList = (kind, feeds) => {
    const list = Array.isArray(feeds) ? feeds.filter(Boolean) : [];
    if (!list.length) return;
    feedStore.latestKind = kind || "";
    feedStore.latestList = list;
  };

  const currentSlideIndex = () => {
    try {
      const container = document.querySelector(".slides-scroll");
      if (!container) return -1;
      const cssText = String(container.getAttribute("style") || container.style.cssText || "");
      const matched = cssText.match(/translate3d\([0-9.]+px,\s*-?([0-9.]+)%/);
      if (matched && matched[1]) return Math.max(0, Math.round(Number(matched[1]) / 100));
    } catch (_) {}
    return -1;
  };

  const syncSlideFeedProfile = () => {
    if (!feedStore.latestList.length) return;
    const idx = currentSlideIndex();
    if (idx < 0 || idx === feedStore.lastSlideIndex) return;
    feedStore.lastSlideIndex = idx;
    const feed = feedStore.latestList[idx];
    if (feed) set_feed(feed);
  };

  const get_queries = (href) => {
    try {
      const url = new URL(href || location.href, location.href);
      return Object.fromEntries(url.searchParams.entries());
    } catch (_) {
      return {};
    }
  };

  const copy = (text) => {
    try {
      const area = document.createElement("textarea");
      area.value = String(text || "");
      area.style.cssText = "position:absolute;top:-9999px;left:-9999px;";
      document.body.appendChild(area);
      area.select();
      document.execCommand("copy");
      document.body.removeChild(area);
    } catch (_) {}
  };

  const emitAndCapture = (event, payload) => {
    bus.emit(event, payload);
    try {
      switch (event) {
        case Events.APILoaded:
          feedStore.apiMethods = payload || {};
          WXU.API = feedStore.apiMethods;
          wrapHook("api_loaded", "", { keys: Object.keys(payload || {}) });
          break;
        case Events.UtilsLoaded:
          feedStore.utilsMethods = payload || {};
          Object.assign(WXU, payload || {});
          wrapHook("utils_loaded", "", { keys: Object.keys(payload || {}) });
          break;
        case Events.Init:
          wrapHook("init", "", { data: payload || {} });
          break;
        case Events.PCFlowLoaded:
          rememberFeedList("pc_flow", payload);
          wrapHook("pc_flow", "", { data: { object: payload || [] } });
          if (payload && payload[0]) set_feed(payload[0]);
          break;
        case Events.RecommendFeedsLoaded:
          rememberFeedList("recommend_feed_list", payload);
          wrapHook("recommend_feed_list", "", { data: { object: payload || [] } });
          break;
        case Events.InteractionedFeedsLoaded:
          rememberFeedList("interactioned_feed_list", payload);
          wrapHook("interactioned_feed_list", "", { data: { object: payload || [] } });
          break;
        case Events.UserFeedsLoaded:
          rememberFeedList("contact_feed_list", payload);
          wrapHook("contact_feed_list", "", { data: { object: payload || [] } });
          break;
        case Events.LiveUserFeedsLoaded:
          rememberFeedList("live_replay_list", payload);
          wrapHook("live_replay_list", "", { data: { object: payload || [] } });
          break;
        case Events.FeedProfileLoaded:
          wrapHook("feed_profile", "", { data: { object: payload || {} } });
          set_feed(payload);
          break;
        case Events.LiveProfileLoaded:
          wrapHook("live_profile", "", { data: payload || {} });
          set_live_feed(payload);
          break;
        case Events.JoinLive:
          wrapHook("join_live", "", { data: payload || {} });
          break;
        case Events.GotoNextFeed:
        case Events.GotoPrevFeed:
        case Events.HomeFeedChanged:
          set_feed(payload);
          break;
        default:
          break;
      }
    } catch (err) {
      postError(err && err.stack ? err.stack : err);
    }
  };

  WXU = {
    Events,
    API: feedStore.apiMethods,
    emit: emitAndCapture,
    onDOMContentLoaded: WXE.onDOMContentLoaded,
    onDOMContentBeforeUnLoaded: WXE.onDOMContentBeforeUnLoaded,
    onWindowLoaded: WXE.onWindowLoaded,
    onWindowUnLoaded: WXE.onWindowUnLoaded,
    onAPILoaded: WXE.onAPILoaded,
    onUtilsLoaded: WXE.onUtilsLoaded,
    onInit: WXE.onInit,
    onPCFlowLoaded: WXE.onPCFlowLoaded,
    onRecommendFeedsLoaded: WXE.onRecommendFeedsLoaded,
    onInteractionedFeedsLoaded: WXE.onInteractionedFeedsLoaded,
    onLiveUserFeedsLoaded: WXE.onLiveUserFeedsLoaded,
    onUserFeedsLoaded: WXE.onUserFeedsLoaded,
    onGotoNextFeed: WXE.onGotoNextFeed,
    onGotoPrevFeed: WXE.onGotoPrevFeed,
    onHomeFeedChanged: WXE.onHomeFeedChanged,
    onFetchFeedProfile: WXE.onFetchFeedProfile,
    onFetchLiveProfile: WXE.onFetchLiveProfile,
    onJoinLive: WXE.onJoinLive,
    onFeed: WXE.onFeed,
    format_feed: formatFeed,
    set_feed,
    set_live_feed,
    set_cur_video() {},
    get_queries,
    copy,
    toast(msg) { console.log("[WXU.toast]", msg); },
    log(params) { postJson("/__wx_channels_api/tip", params || { msg: "" }); },
    error(params) { postJson("/__wx_channels_api/error", params || { msg: "unknown error" }); },
    sleep() { return new Promise((resolve) => setTimeout(resolve, 1000)); },
    config: {},
  };
  
  window.addEventListener("error", (event) => {
    const detail = {
      message: (event && event.message) || "window error",
      filename: (event && event.filename) || "",
      lineno: (event && event.lineno) || 0,
      colno: (event && event.colno) || 0,
      stack: event && event.error && event.error.stack ? event.error.stack : "",
    };
    postError(safeStringify(detail));
  });
  window.addEventListener("unhandledrejection", (event) => {
    const reason = event && event.reason;
    const detail = reason && typeof reason === "object"
      ? { message: String(reason.message || reason), stack: reason.stack || "" }
      : { message: String(reason || "unhandledrejection") };
    postError(safeStringify(detail));
  });
  document.addEventListener("DOMContentLoaded", () => {
    WXE.emit(WXE.Events.DOMContentLoaded, { href: window.location.href });
    setInterval(syncSlideFeedProfile, 1200);
  });
  window.addEventListener("beforeunload", () => {
    WXE.emit(WXE.Events.DOMContentBeforeUnLoaded, { href: window.location.href });
  });
  window.addEventListener("load", () => {
    WXE.emit(WXE.Events.WindowLoaded, { href: window.location.href });
  });
  window.addEventListener("unload", () => {
    WXE.emit(WXE.Events.WindowUnLoaded, { href: window.location.href });
  });
})();
</script>"#;

fn re_finder_pc_flow() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?s)async finderPcFlow\((\w+)\)\{(.*?)\}async"#).unwrap())
}

fn re_finder_init() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?s)async finderInit\(\)\{(.*?)\}async"#).unwrap())
}

fn re_finder_get_recommend() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?s)async finderGetRecommend\((\w+)\)\{(.*?)\}async"#).unwrap())
}

fn re_finder_get_comment_detail() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?s)async finderGetCommentDetail\((\w+)\)\{(.*?)\}async"#).unwrap()
    })
}

fn re_finder_get_interactioned_feed_list() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?s)async finderGetInteractionedFeedList\((\w+)\)\{(.*?)\}\}const"#).unwrap()
    })
}

fn re_finder_user_page() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?s)async finderUserPage\((\w+)\)\{(.*?)\}async"#).unwrap())
}

fn re_finder_get_live_info() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?s)async finderGetLiveInfo\((\w+)\)\{(.*?)\}async"#).unwrap())
}

fn re_finder_live_user_page() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?s)async finderLiveUserPage\((\w+)\)\{(.*?)\}async"#).unwrap())
}

fn re_join_live() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?s)async joinLive\((\w+)\)\{(.*?)\}async"#).unwrap())
}

fn re_go_to_prev_flow() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"goToPrevFlowFeed:([a-zA-Z]{1,})"#).unwrap())
}

fn re_js_export() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"exports?\s*\{"#).unwrap())
}

fn re_js_export_block() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"exports?\s*\{([^}]*)\}"#).unwrap())
}

fn re_go_to_next_flow() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"goToNextFlowFeed:([a-zA-Z]{1,})"#).unwrap())
}

fn re_flow_tab() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"flowTab:([a-zA-Z]{1,})"#).unwrap())
}

fn re_local_flow_tab() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"localFlowTab:([a-zA-Z]{1,})"#).unwrap())
}

fn re_load_local_playlist() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?:\{|,)loadLocalPlaylist:([a-zA-Z]{1,})"#).unwrap())
}

fn re_html_script_src() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"src="([^"]+?\.js)""#).unwrap())
}

fn re_html_script_href() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"href="([^"]+?\.js)""#).unwrap())
}

fn re_js_dep() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#""js/([^"]+?)\.js""#).unwrap())
}

fn re_js_from() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"from\s*"([^"]+?\.js)""#).unwrap())
}

fn re_js_lazy_import() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"import\("([^"]+?\.js)"\)"#).unwrap())
}

fn re_js_import() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"import\s*"([^"]+?\.js)""#).unwrap())
}

fn append_version_query(url: &str) -> String {
    if url.contains("?t=") {
        return url.to_string();
    }
    let ver = current_asset_tag();
    if url.contains('?') {
        format!("{url}&t={ver}")
    } else {
        format!("{url}?t={ver}")
    }
}

fn patch_res_wx_runtime_js(script: &str, path: &str) -> (String, bool) {
    if path.contains("wasm_video_decode") {
        return (script.to_string(), false);
    }

    let mut patched = script.to_string();
    let mut changed = false;

    if path.contains("virtual_svg-icons-register.publish") {
        let next = re_finder_init().replace_all(&patched, |_caps: &regex::Captures| {
            changed = true;
            r#"async finderInit() {
  var result = await (async () => {
    $1
  })();
  WXU.emit(WXU.Events.Init, result.data);
  return result;
}async"#
                .replace("$1", _caps.get(1).map(|m| m.as_str()).unwrap_or_default())
        });
        patched = next.into_owned();

        let next = re_finder_pc_flow().replace_all(&patched, |caps: &regex::Captures| {
            changed = true;
            format!(
                r#"async finderPcFlow({arg}) {{
  var result = await (async () => {{
    {body}
  }})();
  try {{ WXU.emit(WXU.Events.PCFlowLoaded, result.data.object); }} catch (_) {{}}
  return result;
}}async"#,
                arg = &caps[1],
                body = &caps[2]
            )
        });
        patched = next.into_owned();

        let next = re_finder_get_recommend().replace_all(&patched, |caps: &regex::Captures| {
            changed = true;
            format!(
                r#"async finderGetRecommend({arg}) {{
  var result = await (async () => {{
    {body}
  }})();
  try {{ WXU.emit(WXU.Events.RecommendFeedsLoaded, result.data.object); }} catch (_) {{}}
  return result;
}}async"#,
                arg = &caps[1],
                body = &caps[2]
            )
        });
        patched = next.into_owned();

        let next =
            re_finder_get_comment_detail().replace_all(&patched, |caps: &regex::Captures| {
                changed = true;
                format!(
                    r#"async finderGetCommentDetail({arg}) {{
  var result = await (async () => {{
    {body}
  }})();
  try {{ WXU.emit(WXU.Events.FeedProfileLoaded, result.data.object); }} catch (_) {{}}
  return result;
}}async"#,
                    arg = &caps[1],
                    body = &caps[2]
                )
            });
        patched = next.into_owned();

        let next = re_finder_get_interactioned_feed_list().replace_all(
            &patched,
            |caps: &regex::Captures| {
                changed = true;
                format!(
                    r#"async finderGetInteractionedFeedList({arg}) {{
  var result = await (async () => {{
    {body}
  }})();
  try {{ WXU.emit(WXU.Events.InteractionedFeedsLoaded, result.data.object); }} catch (_) {{}}
  return result;
}}}}const"#,
                    arg = &caps[1],
                    body = &caps[2]
                )
            },
        );
        patched = next.into_owned();

        let next = re_finder_user_page().replace_all(&patched, |caps: &regex::Captures| {
            changed = true;
            format!(
                r#"async finderUserPage({arg}) {{
  var result = await (async () => {{
    {body}
  }})();
  try {{ WXU.emit(WXU.Events.UserFeedsLoaded, result.data.object); }} catch (_) {{}}
  return result;
}}async"#,
                arg = &caps[1],
                body = &caps[2]
            )
        });
        patched = next.into_owned();

        let next = re_finder_live_user_page().replace_all(&patched, |caps: &regex::Captures| {
            changed = true;
            format!(
                r#"async finderLiveUserPage({arg}) {{
  var result = await (async () => {{
    {body}
  }})();
  try {{ WXU.emit(WXU.Events.LiveUserFeedsLoaded, result.data.object); }} catch (_) {{}}
  return result;
}}async"#,
                arg = &caps[1],
                body = &caps[2]
            )
        });
        patched = next.into_owned();

        let next = re_finder_get_live_info().replace_all(&patched, |caps: &regex::Captures| {
            changed = true;
            format!(
                r#"async finderGetLiveInfo({arg}) {{
  var result = await (async () => {{
    {body}
  }})();
  try {{ WXU.emit(WXU.Events.LiveProfileLoaded, result.data); }} catch (_) {{}}
  return result;
}}async"#,
                arg = &caps[1],
                body = &caps[2]
            )
        });
        patched = next.into_owned();

        let next = re_join_live().replace_all(&patched, |caps: &regex::Captures| {
            changed = true;
            format!(
                r#"async joinLive({arg}) {{
  var result = await (async () => {{
    {body}
  }})();
  try {{ WXU.emit(WXU.Events.JoinLive, result.data); }} catch (_) {{}}
  return result;
}}async"#,
                arg = &caps[1],
                body = &caps[2]
            )
        });
        patched = next.into_owned();
    }

    patched = re_js_from()
        .replace_all(&patched, |caps: &regex::Captures| {
            format!("from \"{}\"", append_version_query(&caps[1]))
        })
        .into_owned();
    patched = re_js_lazy_import()
        .replace_all(&patched, |caps: &regex::Captures| {
            format!("import(\"{}\")", append_version_query(&caps[1]))
        })
        .into_owned();
    patched = re_js_import()
        .replace_all(&patched, |caps: &regex::Captures| {
            format!("import \"{}\"", append_version_query(&caps[1]))
        })
        .into_owned();
    patched = re_js_dep()
        .replace_all(&patched, |caps: &regex::Captures| {
            format!("\"js/{}.js?t={}\"", &caps[1], current_asset_tag())
        })
        .into_owned();

    if path.contains("virtual_svg-icons-register.publish") {
        if let Some(caps) = re_js_export_block().captures(&patched) {
            let mut locals = Vec::new();
            if let Some(group) = caps.get(1) {
                for item in group.as_str().split(',') {
                    let trimmed = item.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let local = trimmed
                        .split(" as ")
                        .next()
                        .map(str::trim)
                        .unwrap_or_default();
                    if !local.is_empty() {
                        locals.push(local.to_string());
                    }
                }
            }
            if !locals.is_empty() {
                let api_methods = format!("{{{}}}", locals.join(","));
                let api_emit = format!(
                    ";try{{WXU.emit(WXU.Events.APILoaded,{});}}catch(_){{}};export{{",
                    api_methods
                );
                let next = re_js_export()
                    .replace(&patched, |_caps: &regex::Captures| api_emit.clone())
                    .into_owned();
                if next != patched {
                    changed = true;
                    patched = next;
                }
            }
        }
    }

    if path.contains("connect.publish") || path.contains("applyMic.publish") {
        let flow_list_variable_name = re_flow_tab()
            .captures(&patched)
            .and_then(|caps| caps.get(1).map(|m| m.as_str().to_string()))
            .unwrap_or_else(|| "yt".to_string());

        let next = re_go_to_next_flow().replace_all(&patched, |caps: &regex::Captures| {
            format!(
                r#"goToNextFlowFeed:async function(v){{
                        await {callee}(v);
                        if (!{var_name} || !{var_name}.value || !{var_name}.value.feeds) {{
                            return;
                        }}
                        var feed = {var_name}.value.feeds[{var_name}.value.currentFeedIndex];
                        try {{
                          WXU.emit(WXU.Events.GotoNextFeed, feed);
                        }} catch (_) {{}}
                    }}"#,
                callee = &caps[1],
                var_name = flow_list_variable_name
            )
        });
        if next != patched {
            changed = true;
            patched = next.into_owned();
        }

        let prev = re_go_to_prev_flow().replace_all(&patched, |caps: &regex::Captures| {
            format!(
                r#"goToPrevFlowFeed:async function(v){{
                        await {callee}(v);
                        if (!{var_name} || !{var_name}.value || !{var_name}.value.feeds) {{
                            return;
                        }}
                        var feed = {var_name}.value.feeds[{var_name}.value.currentFeedIndex];
                        try {{
                          WXU.emit(WXU.Events.GotoPrevFeed, feed);
                        }} catch (_) {{}}
                    }}"#,
                callee = &caps[1],
                var_name = flow_list_variable_name
            )
        });
        if prev != patched {
            changed = true;
            patched = prev.into_owned();
        }

        let local_flow_list_variable_name = re_local_flow_tab()
            .captures(&patched)
            .and_then(|caps| caps.get(1).map(|m| m.as_str().to_string()))
            .unwrap_or_else(|| "vn".to_string());
        let local = re_load_local_playlist().replace_all(&patched, |caps: &regex::Captures| {
            format!(
                r#",loadLocalPlaylist:async function(...args){{
                        await {callee}(...args);
                        if (!{var_name} || !{var_name}.value || !{var_name}.value.feeds) {{
                            return;
                        }}
                        var feed = {var_name}.value.feeds[{var_name}.value.currentFeedIndex];
                        try {{
                          WXU.emit(WXU.Events.HomeFeedChanged, feed);
                        }} catch (_) {{}}
                    }}"#,
                callee = &caps[1],
                var_name = local_flow_list_variable_name
            )
        });
        if local != patched {
            changed = true;
            patched = local.into_owned();
        }

        let utils_emit = ";try{WXU.emit(WXU.Events.UtilsLoaded,{decodeBase64ToUint64String:decodeBase64ToUint64String,createAdapterFromGlobalMapper:createAdapterFromGlobalMapper,finderJoinLiveMapper:finderJoinLiveMapper});}catch(_){ };export{";
        let next = re_js_export()
            .replace(&patched, |_caps: &regex::Captures| utils_emit.to_string())
            .into_owned();
        if next != patched {
            changed = true;
            patched = next;
        }
    }

    let changed = changed || patched != script;
    (patched, changed)
}

fn should_capture_host(host: &str) -> bool {
    matches!(
        host,
        "channels.weixin.qq.com"
            | "res.wx.qq.com"
            | "localapi.weixin.qq.com"
            | "remoteapi.weixin.qq.com"
            | "official.weixin.qq.com"
    )
}

fn inject_minimal_script_into_html(html: &str) -> String {
    let mut rewritten = re_html_script_src()
        .replace_all(html, |caps: &regex::Captures| {
            format!("src=\"{}\"", append_version_query(&caps[1]))
        })
        .into_owned();
    rewritten = re_html_script_href()
        .replace_all(&rewritten, |caps: &regex::Captures| {
            format!("href=\"{}\"", append_version_query(&caps[1]))
        })
        .into_owned();
    if rewritten.contains("__videounbox_capture_installed__") {
        return rewritten;
    }
    if let Some(index) = rewritten.find("<head>") {
        let mut out = String::with_capacity(rewritten.len() + MINIMAL_CHANNELS_INJECT_SCRIPT.len());
        out.push_str(&rewritten[..index + 6]);
        out.push_str(MINIMAL_CHANNELS_INJECT_SCRIPT);
        out.push_str(&rewritten[index + 6..]);
        out
    } else {
        format!("{MINIMAL_CHANNELS_INJECT_SCRIPT}{rewritten}")
    }
}

fn add_injected_capture(
    service: &Arc<WxService>,
    client_addr: &str,
    payload: InjectedCapturePayload,
) -> Result<()> {
    let parsed = Url::parse(&payload.url).context("解析注入捕获 URL 失败")?;
    let response_json = serde_json::from_str::<serde_json::Value>(&payload.response_body).ok();
    let extracted_data = response_json.as_ref().and_then(extract_interesting_json);
    service.add_capture(CaptureRecord {
        id: now_millis(),
        ts: now_millis(),
        client_addr: client_addr.to_string(),
        scheme: parsed.scheme().to_string(),
        method: if payload.method.is_empty() {
            "GET".to_string()
        } else {
            payload.method
        },
        host: parsed.host_str().unwrap_or_default().to_string(),
        path: parsed.path().to_string(),
        query: parsed.query().unwrap_or_default().to_string(),
        request_headers: HashMap::new(),
        request_body_text: payload.request_body,
        response_status: payload.status,
        response_headers: HashMap::new(),
        response_body_text: truncate_string_bytes(payload.response_body, 64 * 1024),
        response_json,
        extracted_data,
    });
    Ok(())
}

fn add_injected_profile(
    service: &Arc<WxService>,
    client_addr: &str,
    payload: InjectedChannelMediaProfile,
) {
    let response_json = serde_json::to_value(&payload).ok();
    let extracted_data = response_json.clone();
    service.add_capture(CaptureRecord {
        id: now_millis(),
        ts: now_millis(),
        client_addr: client_addr.to_string(),
        scheme: "https".to_string(),
        method: "PROFILE".to_string(),
        host: "channels.weixin.qq.com".to_string(),
        path: "/__wx_channels_api/profile".to_string(),
        query: String::new(),
        request_headers: HashMap::new(),
        request_body_text: serde_json::to_string(&payload).unwrap_or_default(),
        response_status: 200,
        response_headers: HashMap::new(),
        response_body_text: serde_json::to_string(&payload).unwrap_or_default(),
        response_json,
        extracted_data,
    });
}

impl HttpHandler for CaptureProxyHandler {
    async fn should_intercept(
        &mut self,
        _ctx: &HttpContext,
        req: &HyperRequest<ProxyBody>,
    ) -> bool {
        let host = req.uri().host().unwrap_or_default().to_string();
        let path = req.uri().path().to_string();
        let method = req.method().to_string();
        let matched = req.uri().host().map(should_capture_host).unwrap_or(false);
        proxy_log_verbose(|| {
            format!(
                "should_intercept method={} host={} path={} matched={}",
                method,
                host,
                if path.is_empty() { "/" } else { &path },
                matched
            )
        });
        matched
    }

    async fn handle_request(
        &mut self,
        ctx: &HttpContext,
        req: HyperRequest<ProxyBody>,
    ) -> RequestOrResponse {
        let (mut parts, body) = req.into_parts();
        parts.headers.remove("accept-encoding");
        parts.headers.remove("proxy-connection");
        let body_bytes = collect_proxy_body(body).await.unwrap_or_default();
        let uri = parts.uri.clone();
        let scheme = uri.scheme_str().unwrap_or("https").to_string();
        let host = uri.host().unwrap_or_default().to_string();
        let path = uri.path().to_string();
        let query = uri.query().unwrap_or_default().to_string();
        if path == "/__wx_channels_api/capture" {
            let payload = serde_json::from_slice::<InjectedCapturePayload>(&body_bytes)
                .context("解析注入捕获 payload 失败");
            match payload.and_then(|payload| {
                add_injected_capture(&self.service, &ctx.client_addr.to_string(), payload)
            }) {
                Ok(()) => {
                    proxy_log(&format!("injected capture accepted host={host}"));
                    return HyperResponse::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(body_from_bytes(Bytes::from_static(
                            br#"{"code":0,"msg":"ok"}"#,
                        )))
                        .expect("build injected capture response")
                        .into();
                }
                Err(err) => {
                    proxy_log(&format!("injected capture failed: {err}"));
                    return HyperResponse::builder()
                        .status(400)
                        .header("content-type", "application/json")
                        .body(body_from_bytes(Bytes::from_static(
                            br#"{"code":1,"msg":"bad capture"}"#,
                        )))
                        .expect("build injected capture error response")
                        .into();
                }
            }
        }
        if path == "/__wx_channels_api/profile" {
            match serde_json::from_slice::<InjectedChannelMediaProfile>(&body_bytes) {
                Ok(payload) => {
                    add_injected_profile(&self.service, &ctx.client_addr.to_string(), payload);
                    proxy_log("injected profile accepted");
                    return HyperResponse::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(body_from_bytes(Bytes::from_static(
                            br#"{"code":0,"msg":"ok"}"#,
                        )))
                        .expect("build injected profile response")
                        .into();
                }
                Err(err) => {
                    proxy_log(&format!("injected profile failed: {err}"));
                    return HyperResponse::builder()
                        .status(400)
                        .header("content-type", "application/json")
                        .body(body_from_bytes(Bytes::from_static(
                            br#"{"code":1,"msg":"bad profile"}"#,
                        )))
                        .expect("build injected profile error response")
                        .into();
                }
            }
        }
        if path == "/__wx_channels_api/tip" {
            if let Ok(payload) = serde_json::from_slice::<FrontendTipPayload>(&body_bytes) {
                proxy_log(&format!(
                    "frontend tip: {}",
                    truncate_string_bytes(payload.msg, 1024)
                ));
            }
            return HyperResponse::builder()
                .status(200)
                .header("content-type", "application/json")
                .body(body_from_bytes(Bytes::from_static(
                    br#"{"code":0,"msg":"ok"}"#,
                )))
                .expect("build frontend tip response")
                .into();
        }
        if path == "/__wx_channels_api/error" {
            if let Ok(payload) = serde_json::from_slice::<FrontendErrorPayload>(&body_bytes) {
                proxy_log(&format!(
                    "frontend error: {}",
                    truncate_string_bytes(payload.msg, 2048)
                ));
            }
            return HyperResponse::builder()
                .status(200)
                .header("content-type", "application/json")
                .body(body_from_bytes(Bytes::from_static(
                    br#"{"code":0,"msg":"ok"}"#,
                )))
                .expect("build frontend error response")
                .into();
        }
        let draft = CaptureDraft {
            id: now_millis(),
            ts: now_millis(),
            client_addr: ctx.client_addr.to_string(),
            scheme,
            method: parts.method.to_string(),
            host,
            path,
            query,
            request_headers: hyper_headers_to_map(&parts.headers),
            request_body_text: body_to_text(&body_bytes),
        };
        proxy_log(&format!(
            "proxy request method={} host={} path={}{} from {}",
            draft.method,
            draft.host,
            if draft.path.is_empty() {
                "/"
            } else {
                draft.path.as_str()
            },
            if draft.query.is_empty() {
                "".to_string()
            } else {
                format!("?{}", draft.query)
            },
            draft.client_addr
        ));
        proxy_log_verbose(|| {
            format!(
                "proxy request detail method={} scheme={} headers={} body_bytes={}",
                draft.method,
                draft.scheme,
                draft.request_headers.len(),
                body_bytes.len()
            )
        });
        if verbose_logging_enabled()
            && draft.host == "channels.weixin.qq.com"
            && draft.path.starts_with("/web/report-error")
        {
            proxy_log(&format!(
                "channels report-error body={}",
                truncate_string_bytes(draft.request_body_text.clone(), 4096)
            ));
        }
        self.current = Some(draft);
        HyperRequest::from_parts(parts, body_from_bytes(body_bytes)).into()
    }

    async fn handle_response(
        &mut self,
        _ctx: &HttpContext,
        res: HyperResponse<ProxyBody>,
    ) -> HyperResponse<ProxyBody> {
        let (mut parts, body) = res.into_parts();
        let content_type = parts
            .headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let content_type_lower = content_type.to_ascii_lowercase();
        if let Some(draft) = self.current.take() {
            let should_passthrough_stream =
                is_passthrough_media_response(&draft.host, &draft.path, &content_type_lower);
            if should_passthrough_stream {
                proxy_log_verbose(|| {
                    format!(
                        "proxy passthrough stream host={} path={} content_type={}",
                        draft.host,
                        if draft.path.is_empty() {
                            "/"
                        } else {
                            draft.path.as_str()
                        },
                        content_type
                    )
                });
                return HyperResponse::from_parts(parts, body);
            }

            let body_bytes = collect_proxy_body(body).await.unwrap_or_default();
            let final_body_bytes = if injection_enabled()
                && draft.host == "channels.weixin.qq.com"
                && content_type_lower.contains("text/html")
            {
                let html = String::from_utf8_lossy(&body_bytes).to_string();
                let injected = inject_minimal_script_into_html(&html);
                let injected_bytes = Bytes::from(injected.into_bytes());
                parts.headers.remove("content-length");
                proxy_log("injected channels html");
                injected_bytes
            } else if injection_enabled()
                && draft.host == "res.wx.qq.com"
                && content_type_lower.contains("javascript")
            {
                let js = String::from_utf8_lossy(&body_bytes).to_string();
                let (patched, changed) = patch_res_wx_runtime_js(&js, &draft.path);
                if changed {
                    parts.headers.remove("content-length");
                    proxy_log(&format!("patched runtime js for {}", draft.path));
                    Bytes::from(patched.into_bytes())
                } else {
                    body_bytes.clone()
                }
            } else {
                body_bytes.clone()
            };
            let response_text = body_to_text(&final_body_bytes);
            let response_json = serde_json::from_slice::<serde_json::Value>(&final_body_bytes).ok();
            let extracted_data = response_json.as_ref().and_then(extract_interesting_json);
            let normalized_kind = extracted_data.as_ref().and_then(|_| {
                let temp = CaptureRecord {
                    id: draft.id,
                    ts: draft.ts,
                    client_addr: draft.client_addr.clone(),
                    scheme: draft.scheme.clone(),
                    method: draft.method.clone(),
                    host: draft.host.clone(),
                    path: draft.path.clone(),
                    query: draft.query.clone(),
                    request_headers: draft.request_headers.clone(),
                    request_body_text: draft.request_body_text.clone(),
                    response_status: parts.status.as_u16(),
                    response_headers: hyper_headers_to_map(&parts.headers),
                    response_body_text: response_text.clone(),
                    response_json: response_json.clone(),
                    extracted_data: extracted_data.clone(),
                };
                normalize_capture(&temp).map(|item| item.kind)
            });
            proxy_log(&format!(
                "proxy response {} {} status={} bytes={} content_type={} normalized={}",
                draft.host,
                if draft.path.is_empty() {
                    "/"
                } else {
                    draft.path.as_str()
                },
                parts.status.as_u16(),
                final_body_bytes.len(),
                content_type,
                normalized_kind.unwrap_or_else(|| "-".to_string())
            ));
            proxy_log_verbose(|| {
                format!(
                    "proxy response detail method={} headers={} json={} extracted={}",
                    draft.method,
                    parts.headers.len(),
                    response_json.is_some(),
                    extracted_data.is_some()
                )
            });
            self.service.add_capture(CaptureRecord {
                id: draft.id,
                ts: draft.ts,
                client_addr: draft.client_addr,
                scheme: draft.scheme,
                method: draft.method,
                host: draft.host,
                path: draft.path,
                query: draft.query,
                request_headers: draft.request_headers,
                request_body_text: draft.request_body_text,
                response_status: parts.status.as_u16(),
                response_headers: hyper_headers_to_map(&parts.headers),
                response_body_text: response_text,
                response_json,
                extracted_data,
            });
            return HyperResponse::from_parts(parts, body_from_bytes(final_body_bytes));
        }
        let body_bytes = collect_proxy_body(body).await.unwrap_or_default();
        HyperResponse::from_parts(parts, body_from_bytes(body_bytes))
    }
}

fn is_passthrough_media_response(host: &str, path: &str, content_type: &str) -> bool {
    if host == "finder.video.qq.com" || host.ends_with(".video.qq.com") {
        return true;
    }
    if path.contains("/stodownload") {
        return true;
    }
    content_type.starts_with("video/")
        || content_type.starts_with("audio/")
        || content_type.starts_with("image/")
        || content_type.contains("application/octet-stream")
        || content_type.contains("application/vnd.apple.mpegurl")
}

fn run_proxy_server(service: Arc<WxService>, stop: Arc<AtomicBool>) -> Result<()> {
    let addr: SocketAddr = PROXY_ADDR.parse().context("解析代理地址失败")?;
    let ca = load_ca_authority()?;
    append_log(
        &log_path(),
        &format!(
            "native mitm proxy listening on {PROXY_ADDR}, ca={}",
            ca_cert_path().display()
        ),
    );

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("创建 tokio runtime 失败")?;

    rt.block_on(async move {
        let graceful = async move {
            while !stop.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        };

        let proxy = Proxy::builder()
            .with_addr(addr)
            .with_ca(ca)
            .with_rustls_connector(aws_lc_rs::default_provider())
            .with_http_handler(CaptureProxyHandler::new(service))
            .with_graceful_shutdown(graceful)
            .build()
            .map_err(|err| anyhow!(err.to_string()))?;

        proxy.start().await.map_err(|err| anyhow!(err.to_string()))
    })
}

fn handle_api_request(mut request: Request, service: &Arc<WxService>) {
    let method = request.method().clone();
    let url = request.url().to_string();
    let (path, query) = split_url(&url);

    match (method, path.as_str()) {
        (Method::Get, "/proxy.pac") => {
            let response = Response::from_string(pac_script())
                .with_header(
                    Header::from_bytes(
                        "Content-Type",
                        "application/x-ns-proxy-autoconfig; charset=utf-8",
                    )
                    .expect("proxy pac content-type header"),
                )
                .with_header(
                    Header::from_bytes("Cache-Control", "no-store")
                        .expect("proxy pac cache-control header"),
                );
            let _ = request.respond(response);
        }
        (Method::Get, "/api/status") => {
            let data = serde_json::json!({
                "code": 0,
                "msg": "ok",
                "data": {
                    "version": env!("CARGO_PKG_VERSION"),
                    "channels": {"available": true},
                    "mode": "native-rust",
                    "proxy": {
                        "addr": PROXY_ADDR,
                        "ca_cert_path": ca_cert_path().to_string_lossy().to_string()
                    },
                    "captures": {
                        "count": service.list_captures(CAPTURE_LIMIT).len()
                    }
                }
            });
            respond_json(request, 200, &data);
        }
        (Method::Get, "/api/capture/list") => {
            let limit = query
                .get("limit")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(50)
                .min(CAPTURE_LIMIT);
            let captures = service.list_captures(limit);
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data":{"list": captures, "total": captures.len()}}),
            );
        }
        (Method::Get, "/api/capture/latest") => {
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data": service.latest_capture()}),
            );
        }
        (Method::Get, "/api/channels/capture/list") => {
            let limit = query
                .get("limit")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(50)
                .min(CAPTURE_LIMIT);
            let list = service.normalized_captures(limit);
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data":{"list": list, "total": list.len()}}),
            );
        }
        (Method::Get, "/api/channels/contact/search/latest") => {
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data": service.latest_normalized_capture("contact_search")}),
            );
        }
        (Method::Get, "/api/channels/contact/feed/list/latest") => {
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data": service.latest_normalized_capture("contact_feed_list")}),
            );
        }
        (Method::Get, "/api/channels/pc/flow/latest") => {
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data": service.latest_normalized_capture("pc_flow")}),
            );
        }
        (Method::Get, "/api/channels/recommend/feed/list/latest") => {
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data": service.latest_normalized_capture("recommend_feed_list")}),
            );
        }
        (Method::Get, "/api/channels/live/replay/list/latest") => {
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data": service.latest_normalized_capture("live_replay_list")}),
            );
        }
        (Method::Get, "/api/channels/interactioned/list/latest") => {
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data": service.latest_normalized_capture("interactioned_feed_list")}),
            );
        }
        (Method::Get, "/api/channels/feed/profile/latest") => {
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data": service.latest_normalized_capture("feed_profile")}),
            );
        }
        (Method::Get, "/api/channels/live/profile/latest") => {
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data": service.latest_normalized_capture("live_profile")}),
            );
        }
        (Method::Get, "/api/channels/join/live/latest") => {
            respond_json(
                request,
                200,
                &serde_json::json!({"code":0,"msg":"ok","data": service.latest_normalized_capture("join_live")}),
            );
        }
        (Method::Post, "/api/capture/clear") => {
            service.clear_captures();
            respond_json(request, 200, &serde_json::json!({"code":0,"msg":"ok","data":null}));
        }
        (Method::Get, "/api/proxy/cert") => {
            let path = match ensure_ca_files() {
                Ok((cert, _)) => cert,
                Err(err) => {
                    respond_error(request, 500, &err.to_string());
                    return;
                }
            };
            serve_local_file(request, path);
        }
        (Method::Get, "/api/task/list") => {
            let status = query.get("status").map(|value| value.as_str());
            let page = query
                .get("page")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            let page_size = query
                .get("page_size")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(20);
            let list = service.list_tasks(status);
            let total = list.len();
            let start = (page.saturating_sub(1)).saturating_mul(page_size).min(total);
            let end = (start + page_size).min(total);
            let data = serde_json::json!({
                "code": 0,
                "msg": "ok",
                "data": {
                    "list": &list[start..end],
                    "total": total,
                    "page": page,
                    "page_size": page_size
                }
            });
            respond_json(request, 200, &data);
        }
        (Method::Get, "/api/task/profile") => match query.get("id") {
            Some(id) => match service.task_profile(id) {
                Ok((path, name)) => respond_json(
                    request,
                    200,
                    &serde_json::json!({"code": 0, "msg": "ok", "data": {"path": path, "name": name}}),
                ),
                Err(err) => respond_error(request, 404, &err.to_string()),
            },
            None => respond_error(request, 400, "missing task id"),
        },
        (Method::Post, "/api/task/create2") => match read_json::<CreateDownloadTaskPayload>(&mut request) {
            Ok(payload) => match service.create_task(payload) {
                Ok(id) => respond_json(
                    request,
                    200,
                    &serde_json::json!({"code": 0, "msg": "ok", "data": {"id": id}}),
                ),
                Err(err) => respond_error(request, 400, &err.to_string()),
            },
            Err(err) => respond_error(request, 400, &err.to_string()),
        },
        (Method::Post, "/api/task/start") | (Method::Post, "/api/task/resume") => {
            match read_json::<TaskIdPayload>(&mut request) {
                Ok(payload) => match service.resume_task(&payload.id) {
                    Ok(()) => respond_json(
                        request,
                        200,
                        &serde_json::json!({"code": 0, "msg": "ok", "data": {"id": payload.id}}),
                    ),
                    Err(err) => respond_error(request, 400, &err.to_string()),
                },
                Err(err) => respond_error(request, 400, &err.to_string()),
            }
        }
        (Method::Post, "/api/task/pause") => match read_json::<TaskIdPayload>(&mut request) {
            Ok(payload) => match service.pause_task(&payload.id) {
                Ok(()) => respond_json(
                    request,
                    200,
                    &serde_json::json!({"code": 0, "msg": "ok", "data": {"id": payload.id}}),
                ),
                Err(err) => respond_error(request, 400, &err.to_string()),
            },
            Err(err) => respond_error(request, 400, &err.to_string()),
        },
        (Method::Post, "/api/task/delete") => match read_json::<TaskIdPayload>(&mut request) {
            Ok(payload) => match service.delete_task(&payload.id) {
                Ok(()) => respond_json(
                    request,
                    200,
                    &serde_json::json!({"code": 0, "msg": "ok", "data": {"id": payload.id}}),
                ),
                Err(err) => respond_error(request, 404, &err.to_string()),
            },
            Err(err) => respond_error(request, 400, &err.to_string()),
        },
        (Method::Post, "/api/task/clear") => {
            service.clear_tasks();
            respond_json(request, 200, &serde_json::json!({"code": 0, "msg": "ok", "data": null}));
        }
        (Method::Get, "/api/file") => match query.get("path") {
            Some(path) => match file_meta_response(path) {
                Ok(data) => respond_json(
                    request,
                    200,
                    &serde_json::json!({"code": 0, "msg": "ok", "data": data}),
                ),
                Err(err) => respond_error(request, 404, &err.to_string()),
            },
            None => respond_error(request, 400, "missing path"),
        },
        (Method::Get, "/file") => {
            let path = query
                .get("path")
                .cloned()
                .or_else(|| query.get("id").and_then(|id| service.task_profile(id).ok().map(|(dir, name)| format!("{dir}/{name}"))));
            match path {
                Some(path) => serve_local_file(request, PathBuf::from(path)),
                None => respond_error(request, 400, "missing path or id"),
            }
        }
        (Method::Get, "/play") => match query.get("url") {
            Some(target) => match play_remote(target, query.get("key"), query.get("enc_len")) {
                Ok((bytes, content_type)) => respond_binary(request, 200, bytes, &content_type),
                Err(err) => respond_error(request, 400, &err.to_string()),
            },
            None => respond_error(request, 400, "missing targetURL"),
        },
        (Method::Get, "/preview") => {
            let html = "<html><body style='font-family:sans-serif;background:#111;color:#eee'><h3>VideoUnbox Native Rust Preview</h3><p>请通过 /api/task/profile + /file 使用预览。</p></body></html>";
            respond_html(request, 200, html);
        }
        _ => respond_html(
            request,
            404,
            "<!doctype html><html><body><h1>404</h1><p>Native Rust backend route not found.</p></body></html>",
        ),
    }
}

fn read_json<T: for<'de> Deserialize<'de>>(request: &mut Request) -> Result<T> {
    let mut body = String::new();
    request
        .as_reader()
        .read_to_string(&mut body)
        .context("读取请求体失败")?;
    serde_json::from_str(&body).context("JSON 解析失败")
}

fn split_url(url: &str) -> (String, HashMap<String, String>) {
    if let Some((path, query)) = url.split_once('?') {
        (path.to_string(), parse_query(query))
    } else {
        (url.to_string(), HashMap::new())
    }
}

fn parse_query(query: &str) -> HashMap<String, String> {
    form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect::<HashMap<_, _>>()
}

async fn collect_proxy_body(body: ProxyBody) -> Result<Bytes> {
    let collected = body
        .collect()
        .await
        .map_err(|err| anyhow!(err.to_string()))?;
    Ok(collected.to_bytes())
}

fn body_from_bytes(bytes: Bytes) -> ProxyBody {
    ProxyBody::from(Full::new(bytes))
}

fn hyper_headers_to_map(headers: &hudsucker::hyper::HeaderMap) -> HashMap<String, String> {
    headers
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                v.to_str().unwrap_or("<binary>").to_string(),
            )
        })
        .collect()
}

fn body_to_text(bytes: &Bytes) -> String {
    let text = String::from_utf8_lossy(bytes).to_string();
    truncate_string_bytes(text, 64 * 1024)
}

fn parse_request_json(text: &str) -> Option<serde_json::Value> {
    serde_json::from_str(text).ok()
}

fn normalize_capture(capture: &CaptureRecord) -> Option<NormalizedChannelsCapture> {
    let request_json = parse_request_json(&capture.request_body_text);
    let response_json = capture.response_json.as_ref()?;
    let kind = classify_capture_kind(capture, request_json.as_ref(), response_json)?;
    let data =
        normalize_capture_payload(&kind, response_json).unwrap_or_else(|| response_json.clone());
    Some(NormalizedChannelsCapture {
        kind,
        capture_id: capture.id,
        ts: capture.ts,
        host: capture.host.clone(),
        path: capture.path.clone(),
        query: capture.query.clone(),
        request: request_json,
        data,
    })
}

fn classify_capture_kind(
    capture: &CaptureRecord,
    request_json: Option<&serde_json::Value>,
    response_json: &serde_json::Value,
) -> Option<String> {
    let path = capture.path.to_ascii_lowercase();
    if path == "/__wx_channels_api/profile" {
        return Some("feed_profile".to_string());
    }
    for kind in [
        "contact_search",
        "api_loaded",
        "utils_loaded",
        "init",
        "pc_flow",
        "recommend_feed_list",
        "contact_feed_list",
        "live_replay_list",
        "interactioned_feed_list",
        "feed_profile",
        "live_profile",
        "join_live",
    ] {
        if path.contains(&format!("/__wx_channels_hook/{kind}")) {
            return Some(kind.to_string());
        }
    }
    if path.contains("finderpcflow") && response_json.pointer("/data/object").is_some() {
        return Some("pc_flow".to_string());
    }
    if path.contains("findergetrecommend") && response_json.pointer("/data/object").is_some() {
        return Some("recommend_feed_list".to_string());
    }
    if path.contains("findergetliveinfo") {
        return Some("live_profile".to_string());
    }
    if path.contains("joinlive") {
        return Some("join_live".to_string());
    }
    if path.contains("live") && response_json.pointer("/data/object").is_some() {
        return Some("live_replay_list".to_string());
    }
    if request_json.and_then(|v| v.get("keyword")).is_some()
        || response_json.pointer("/data/infoList").is_some()
    {
        return Some("contact_search".to_string());
    }
    if request_json.and_then(|v| v.get("flag")).is_some() {
        return Some("interactioned_feed_list".to_string());
    }
    if request_json.and_then(|v| v.get("oid")).is_some()
        || request_json.and_then(|v| v.get("nid")).is_some()
        || request_json.and_then(|v| v.get("eid")).is_some()
        || response_json.pointer("/data/commentInfo").is_some()
    {
        return Some("feed_profile".to_string());
    }
    if request_json.and_then(|v| v.get("username")).is_some()
        && response_json.pointer("/data/object").is_some()
    {
        if path.contains("live") {
            return Some("live_replay_list".to_string());
        }
        return Some("contact_feed_list".to_string());
    }
    None
}

fn normalize_capture_payload(
    kind: &str,
    response_json: &serde_json::Value,
) -> Option<serde_json::Value> {
    if (kind == "feed_profile" || kind == "live_profile")
        && response_json.get("type").is_some()
        && response_json.get("url").is_some()
    {
        return Some(serde_json::json!({
            "feed": response_json.clone(),
            "comment_count": 0,
            "user_tags": []
        }));
    }
    match kind {
        "contact_search" => normalize_contact_search(response_json),
        "pc_flow"
        | "recommend_feed_list"
        | "contact_feed_list"
        | "live_replay_list"
        | "interactioned_feed_list" => normalize_feed_list(response_json),
        "feed_profile" | "live_profile" => normalize_feed_profile(response_json),
        "api_loaded" | "utils_loaded" | "init" | "join_live" => Some(response_json.clone()),
        _ => None,
    }
}

fn normalize_contact_search(response_json: &serde_json::Value) -> Option<serde_json::Value> {
    let list = response_json.pointer("/data/infoList")?.as_array()?;
    let items = list
        .iter()
        .map(|item| ChannelsContactItem {
            username: item
                .pointer("/contact/username")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            nickname: item
                .pointer("/contact/nickname")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            avatar_url: item
                .pointer("/contact/headUrl")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            signature: item
                .pointer("/contact/signature")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
        })
        .collect::<Vec<_>>();
    Some(serde_json::json!({
        "list": items,
        "next_marker": response_json.pointer("/data/lastBuff").and_then(|v| v.as_str()).unwrap_or_default(),
        "continue_flag": response_json.pointer("/data/continueFlag").and_then(|v| v.as_i64()).unwrap_or(0)
    }))
}

fn normalize_feed_list(response_json: &serde_json::Value) -> Option<serde_json::Value> {
    let list = response_json.pointer("/data/object")?.as_array()?;
    let items = list
        .iter()
        .filter_map(feed_profile_from_object)
        .collect::<Vec<_>>();
    Some(serde_json::json!({
        "list": items,
        "next_marker": response_json.pointer("/data/lastBuffer").and_then(|v| v.as_str()).unwrap_or_default(),
        "continue_flag": response_json.pointer("/data/continueFlag").and_then(|v| v.as_i64()).unwrap_or(0),
        "contact": {
            "username": response_json.pointer("/data/contact/username").and_then(|v| v.as_str()).unwrap_or_default(),
            "nickname": response_json.pointer("/data/contact/nickname").and_then(|v| v.as_str()).unwrap_or_default(),
            "avatar_url": response_json.pointer("/data/contact/headUrl").and_then(|v| v.as_str()).unwrap_or_default(),
        }
    }))
}

fn normalize_feed_profile(response_json: &serde_json::Value) -> Option<serde_json::Value> {
    let object = response_json.pointer("/data/object")?;
    let feed = feed_profile_from_object(object)?;
    Some(serde_json::json!({
        "feed": feed,
        "comment_count": response_json.pointer("/data/commentCount").and_then(|v| v.as_i64()).unwrap_or(0),
        "user_tags": response_json.pointer("/data/userTags").cloned().unwrap_or_else(|| serde_json::json!([]))
    }))
}

fn feed_profile_from_object(object: &serde_json::Value) -> Option<ChannelsFeedProfile> {
    let media = object.pointer("/objectDesc/media/0")?;
    Some(ChannelsFeedProfile {
        id: object
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        nonce_id: object
            .get("objectNonceId")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        source_url: object
            .get("source_url")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        url: format!(
            "{}{}",
            media
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or_default(),
            media
                .get("urlToken")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
        ),
        title: object
            .pointer("/objectDesc/description")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        decrypt_key: media
            .get("decodeKey")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        cover_url: media
            .get("coverUrl")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        cover_width: media.get("width").and_then(|v| v.as_f64()).unwrap_or(0.0) as i64,
        cover_height: media.get("height").and_then(|v| v.as_f64()).unwrap_or(0.0) as i64,
        duration: media
            .get("videoPlayLen")
            .and_then(|v| v.as_i64())
            .unwrap_or(0),
        file_size: media.get("fileSize").and_then(|v| v.as_i64()).unwrap_or(0),
        created_at: object
            .get("createtime")
            .and_then(|v| v.as_i64())
            .unwrap_or(0),
        contact: ChannelsFeedAccount {
            username: object
                .pointer("/contact/username")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            nickname: object
                .pointer("/contact/nickname")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            avatar_url: object
                .pointer("/contact/headUrl")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
        },
    })
}

fn download_assets_from_value(value: &serde_json::Value) -> Option<Vec<WxDownloadAsset>> {
    let profile = serde_json::from_value::<InjectedChannelMediaProfile>(value.clone()).ok()?;
    let mut items = Vec::new();
    let title = if profile.title.trim().is_empty() {
        profile
            .contact
            .as_ref()
            .map(|contact| contact.nickname.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "wx_channels".to_string())
    } else {
        profile.title.trim().to_string()
    };
    let base_name = sanitize_file_name(&truncate_string_bytes(title.clone(), 80));
    let suffix_id = if !profile.id.is_empty() {
        profile.id.clone()
    } else if !profile.nonce_id.is_empty() {
        profile.nonce_id.clone()
    } else {
        now_millis().to_string()
    };

    match profile.r#type.as_str() {
        "live" => {
            if !profile.url.trim().is_empty() {
                let ext = if profile.url.contains(".flv") {
                    "flv"
                } else if profile.url.contains(".m3u8") {
                    "m3u8"
                } else {
                    "mp4"
                };
                items.push(WxDownloadAsset {
                    kind: "live".to_string(),
                    label: format!("直播 · {}", title),
                    subtitle: profile
                        .contact
                        .as_ref()
                        .map(|contact| contact.nickname.clone())
                        .unwrap_or_else(|| "直播流".to_string()),
                    file_name: ensure_extension(format!("{base_name}_{suffix_id}.{ext}")),
                    url: profile.url.clone(),
                    cover_url: if profile.cover_url.is_empty() {
                        None
                    } else {
                        Some(profile.cover_url.clone())
                    },
                    decrypt_key: None,
                    enc_len: DEFAULT_ENC_LEN,
                });
            }
        }
        "picture" => {
            for (idx, file) in profile.files.iter().enumerate() {
                if file.url.trim().is_empty() {
                    continue;
                }
                let ext = Url::parse(&file.url)
                    .ok()
                    .and_then(|url| {
                        Path::new(url.path())
                            .extension()
                            .and_then(|value| value.to_str())
                            .map(|value| value.to_ascii_lowercase())
                    })
                    .filter(|ext| !ext.is_empty())
                    .unwrap_or_else(|| "jpg".to_string());
                items.push(WxDownloadAsset {
                    kind: "picture".to_string(),
                    label: format!("图片 {} · {}", idx + 1, title),
                    subtitle: profile
                        .contact
                        .as_ref()
                        .map(|contact| contact.nickname.clone())
                        .unwrap_or_else(|| "图片".to_string()),
                    file_name: format!("{base_name}_{suffix_id}_{}.{}", idx + 1, ext),
                    url: file.url.clone(),
                    cover_url: None,
                    decrypt_key: None,
                    enc_len: DEFAULT_ENC_LEN,
                });
            }
        }
        _ => {
            if !profile.url.trim().is_empty() {
                let cover = if profile.cover_url.is_empty() {
                    None
                } else {
                    Some(profile.cover_url.clone())
                };
                let decrypt_key = profile.key.parse::<u64>().ok();
                let mut seen_specs = HashSet::new();

                items.push(WxDownloadAsset {
                    kind: "media".to_string(),
                    label: "原始".to_string(),
                    subtitle: "原始视频 / 最高质量".to_string(),
                    file_name: format!("{base_name}_{suffix_id}_original.mp4"),
                    url: append_video_spec_flag(&profile.url, "original"),
                    cover_url: cover.clone(),
                    decrypt_key,
                    enc_len: DEFAULT_ENC_LEN,
                });

                let mut specs = profile.spec.clone();
                specs.sort_by(|a, b| compare_media_specs(a, b));
                for spec in specs {
                    let file_format = spec.file_format.trim();
                    if file_format.is_empty() || !seen_specs.insert(file_format.to_string()) {
                        continue;
                    }
                    items.push(WxDownloadAsset {
                        kind: "media".to_string(),
                        label: format_media_spec_short_label(&spec),
                        subtitle: format_media_spec_label(&spec),
                        file_name: format!(
                            "{base_name}_{suffix_id}_{}.mp4",
                            sanitize_file_name(file_format)
                        ),
                        url: append_video_spec_flag(&profile.url, file_format),
                        cover_url: cover.clone(),
                        decrypt_key,
                        enc_len: DEFAULT_ENC_LEN,
                    });
                }
            }
        }
    }

    if !profile.cover_url.trim().is_empty() {
        items.push(WxDownloadAsset {
            kind: "cover".to_string(),
            label: format!("封面 · {}", title),
            subtitle: profile
                .contact
                .as_ref()
                .map(|contact| contact.nickname.clone())
                .unwrap_or_else(|| "封面图".to_string()),
            file_name: format!("{base_name}_{suffix_id}_cover.jpg"),
            url: profile.cover_url.clone(),
            cover_url: Some(profile.cover_url),
            decrypt_key: None,
            enc_len: DEFAULT_ENC_LEN,
        });
    }

    if items.is_empty() {
        None
    } else {
        Some(items)
    }
}

fn append_video_spec_flag(url: &str, spec: &str) -> String {
    if spec.trim().is_empty() {
        return url.to_string();
    }
    let separator = if url.contains('?') { '&' } else { '?' };
    format!("{url}{separator}X-snsvideoflag={spec}")
}

fn compare_media_specs(
    a: &InjectedChannelMediaSpec,
    b: &InjectedChannelMediaSpec,
) -> std::cmp::Ordering {
    b.width
        .saturating_mul(b.height)
        .cmp(&a.width.saturating_mul(a.height))
        .then_with(|| a.level_order.cmp(&b.level_order))
        .then_with(|| b.video_bitrate.cmp(&a.video_bitrate))
        .then_with(|| b.bit_rate.cmp(&a.bit_rate))
        .then_with(|| a.file_format.cmp(&b.file_format))
}

fn format_media_spec_short_label(spec: &InjectedChannelMediaSpec) -> String {
    let mut parts = Vec::new();
    if spec.width > 0 && spec.height > 0 {
        parts.push(format!("{}x{}", spec.width, spec.height));
    }
    if !spec.file_format.trim().is_empty() {
        parts.push(spec.file_format.trim().to_string());
    }
    if parts.is_empty() {
        "规格".to_string()
    } else {
        parts.join(" ")
    }
}

fn format_media_spec_label(spec: &InjectedChannelMediaSpec) -> String {
    let mut parts = Vec::new();
    if spec.width > 0 && spec.height > 0 {
        parts.push(format!("{}x{}", spec.width, spec.height));
    }
    let codec = if !spec.coding_format.trim().is_empty() {
        spec.coding_format.trim()
    } else {
        spec.codec.trim()
    };
    if !codec.is_empty() {
        parts.push(codec.to_string());
    }
    let total_kbps = if spec.video_bitrate > 0 || spec.audio_bitrate > 0 {
        spec.video_bitrate.saturating_add(spec.audio_bitrate)
    } else {
        0
    };
    if total_kbps > 0 {
        let mbps = (total_kbps as f64) / 1024.0;
        parts.push(
            format!("{:.1}Mbps", mbps)
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string(),
        );
    } else if spec.bit_rate > 0 {
        let mbps = (spec.bit_rate as f64 * 8.0) / 1024.0;
        parts.push(
            format!("{:.1}Mbps", mbps)
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string(),
        );
    }
    let quality = match spec.level_order {
        i64::MIN..=100 => Some("高"),
        101..=200 => Some("中"),
        201..=300 => Some("低"),
        _ => None,
    };
    if let Some(quality) = quality {
        parts.push(quality.to_string());
    }
    if parts.is_empty() {
        if spec.file_format.trim().is_empty() {
            "视频规格".to_string()
        } else {
            spec.file_format.trim().to_string()
        }
    } else if spec.file_format.trim().is_empty() {
        parts.join(" · ")
    } else {
        format!("{} ({})", parts.join(" · "), spec.file_format.trim())
    }
}

fn truncate_string_bytes(mut s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut cut = max_bytes.min(s.len());
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    if cut == 0 {
        return "…".to_string();
    }
    s.truncate(cut);
    s.push('…');
    s
}

fn extract_interesting_json(value: &serde_json::Value) -> Option<serde_json::Value> {
    let data = value.get("data")?;
    if let Some(object) = data.get("object") {
        return Some(object.clone());
    }
    if let Some(list) = data.get("infoList") {
        return Some(list.clone());
    }
    if let Some(contact) = data.get("contact") {
        return Some(contact.clone());
    }
    Some(data.clone())
}

fn respond_json(request: Request, status: u16, value: &serde_json::Value) {
    let body = serde_json::to_vec(value)
        .unwrap_or_else(|_| b"{\"code\":500,\"msg\":\"json encode error\"}".to_vec());
    let response = Response::from_data(body)
        .with_status_code(StatusCode(status))
        .with_header(content_type_header("application/json; charset=utf-8"));
    let _ = request.respond(response);
}

fn respond_error(request: Request, status: u16, message: &str) {
    respond_json(
        request,
        status,
        &serde_json::json!({"code": status, "msg": message, "data": null}),
    );
}

fn respond_html(request: Request, status: u16, html: &str) {
    let response = Response::from_string(html.to_string())
        .with_status_code(StatusCode(status))
        .with_header(content_type_header("text/html; charset=utf-8"));
    let _ = request.respond(response);
}

fn respond_binary(request: Request, status: u16, data: Vec<u8>, content_type: &str) {
    let response = Response::from_data(data)
        .with_status_code(StatusCode(status))
        .with_header(content_type_header(content_type));
    let _ = request.respond(response);
}

fn content_type_header(value: &str) -> Header {
    Header::from_bytes(&b"Content-Type"[..], value.as_bytes()).expect("valid header")
}

fn file_meta_response(path: &str) -> Result<serde_json::Value> {
    let path = PathBuf::from(path);
    let meta =
        fs::metadata(&path).with_context(|| format!("file not found: {}", path.display()))?;
    if meta.is_dir() {
        bail!("path is a directory");
    }
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let kind = match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" => "image",
        "mp3" | "mp4" | "mov" | "m4a" | "mkv" | "webm" => "video",
        _ => "file",
    };
    Ok(serde_json::json!({
        "type": kind,
        "url": format!("/file?path={}", urlencoding(&path.to_string_lossy()))
    }))
}

fn serve_local_file(request: Request, path: PathBuf) {
    match fs::read(&path) {
        Ok(data) => {
            let ct = mime_from_path(&path);
            respond_binary(request, 200, data, ct);
        }
        Err(err) => respond_error(request, 404, &format!("file not found: {err}")),
    }
}

fn play_remote(
    target_url: &str,
    key: Option<&String>,
    enc_len: Option<&String>,
) -> Result<(Vec<u8>, String)> {
    let normalized = if target_url.starts_with("http://") || target_url.starts_with("https://") {
        target_url.to_string()
    } else {
        format!("https://{target_url}")
    };
    let parsed = Url::parse(&normalized).context("Invalid URL")?;
    let client = Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .context("构建请求客户端失败")?;
    let response = client
        .get(parsed.clone())
        .send()
        .context("拉取远端媒体失败")?;
    let status = response.status();
    if !status.is_success() {
        bail!("远端响应失败: HTTP {}", status.as_u16());
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_string())
        .unwrap_or_else(|| mime_from_url(&parsed));
    let mut bytes = response.bytes().context("读取远端媒体失败")?.to_vec();
    if let Some(key) = key {
        let key = key.parse::<u64>().context("invalid decryptKey")?;
        let limit = enc_len
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(DEFAULT_ENC_LEN);
        decrypt_in_place(&mut bytes, limit, key);
    }
    Ok((bytes, content_type))
}

fn sanitize_relative_dir(input: &str) -> Result<String> {
    let cleaned = input.trim().replace('\\', "/");
    if cleaned.is_empty() {
        return Ok(String::new());
    }
    let parts = cleaned
        .split('/')
        .filter(|value| !value.is_empty())
        .map(|value| value.trim())
        .collect::<Vec<_>>();
    if parts.iter().any(|part| *part == "." || *part == "..") {
        bail!("invalid path segment");
    }
    Ok(parts.join("/"))
}

fn sanitize_file_name(input: &str) -> String {
    let mut out = String::new();
    for ch in input.trim().chars() {
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control() {
            continue;
        }
        out.push(ch);
    }
    out.trim_matches('.').trim().to_string()
}

fn infer_filename_from_url(input: &str) -> String {
    Url::parse(input)
        .ok()
        .and_then(|url| {
            url.path_segments()
                .and_then(|mut segs| segs.next_back().map(|value| value.to_string()))
        })
        .map(|value| sanitize_file_name(&value))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("wx_{}", now_millis()))
}

fn ensure_extension(file_name: String) -> String {
    if Path::new(&file_name).extension().is_some() {
        file_name
    } else {
        format!("{file_name}.mp4")
    }
}

fn ensure_unique_name(dir: &Path, file_name: &str) -> String {
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("file");
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{value}"))
        .unwrap_or_default();
    let mut candidate = format!("{stem}{ext}");
    let mut index = 1_u32;
    while dir.join(&candidate).exists() {
        candidate = format!("{stem}_{index}{ext}");
        index += 1;
    }
    candidate
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn mime_from_url(url: &Url) -> String {
    let path = Path::new(url.path());
    mime_from_path(path).to_string()
}

fn mime_from_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

fn urlencoding(input: &str) -> String {
    form_urlencoded::byte_serialize(input.as_bytes()).collect()
}

fn decrypt_file(path: &Path, key: u64, enc_len: u32) -> Result<()> {
    let mut data =
        fs::read(path).with_context(|| format!("读取待解密文件失败: {}", path.display()))?;
    decrypt_in_place(&mut data, enc_len, key);
    fs::write(path, data).with_context(|| format!("写回解密文件失败: {}", path.display()))?;
    Ok(())
}

fn decrypt_in_place(data: &mut [u8], enc_len: u32, key: u64) {
    if data.is_empty() || data.len() < enc_len as usize {
        return;
    }
    let mut isaac = Isaac64::new(key);
    let mut offset = 0usize;
    while offset < enc_len as usize {
        let rand = isaac.next_u64().to_be_bytes();
        for byte in rand {
            if offset >= enc_len as usize {
                return;
            }
            data[offset] ^= byte;
            offset += 1;
        }
    }
}

struct Isaac64 {
    rand_cnt: usize,
    seed: [u64; 256],
    mm: [u64; 256],
    aa: u64,
    bb: u64,
    cc: u64,
}

impl Isaac64 {
    fn new(enc_key: u64) -> Self {
        let mut ctx = Self {
            rand_cnt: 255,
            seed: [0; 256],
            mm: [0; 256],
            aa: 0,
            bb: 0,
            cc: 0,
        };
        ctx.rand64_init(enc_key);
        ctx
    }

    fn next_u64(&mut self) -> u64 {
        let result = self.seed[self.rand_cnt];
        if self.rand_cnt == 0 {
            self.isaac64();
            self.rand_cnt = 255;
        } else {
            self.rand_cnt -= 1;
        }
        result
    }

    fn rand64_init(&mut self, enc_key: u64) {
        const GOLDEN: u64 = 0x9e3779b97f4a7c13;
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (
            GOLDEN, GOLDEN, GOLDEN, GOLDEN, GOLDEN, GOLDEN, GOLDEN, GOLDEN,
        );
        self.seed[0] = enc_key;
        for _ in 0..4 {
            mix64(
                &mut a, &mut b, &mut c, &mut d, &mut e, &mut f, &mut g, &mut h,
            );
        }
        for i in (0..256).step_by(8) {
            a = a.wrapping_add(self.seed[i]);
            b = b.wrapping_add(self.seed[i + 1]);
            c = c.wrapping_add(self.seed[i + 2]);
            d = d.wrapping_add(self.seed[i + 3]);
            e = e.wrapping_add(self.seed[i + 4]);
            f = f.wrapping_add(self.seed[i + 5]);
            g = g.wrapping_add(self.seed[i + 6]);
            h = h.wrapping_add(self.seed[i + 7]);
            mix64(
                &mut a, &mut b, &mut c, &mut d, &mut e, &mut f, &mut g, &mut h,
            );
            self.mm[i] = a;
            self.mm[i + 1] = b;
            self.mm[i + 2] = c;
            self.mm[i + 3] = d;
            self.mm[i + 4] = e;
            self.mm[i + 5] = f;
            self.mm[i + 6] = g;
            self.mm[i + 7] = h;
        }
        for i in (0..256).step_by(8) {
            a = a.wrapping_add(self.mm[i]);
            b = b.wrapping_add(self.mm[i + 1]);
            c = c.wrapping_add(self.mm[i + 2]);
            d = d.wrapping_add(self.mm[i + 3]);
            e = e.wrapping_add(self.mm[i + 4]);
            f = f.wrapping_add(self.mm[i + 5]);
            g = g.wrapping_add(self.mm[i + 6]);
            h = h.wrapping_add(self.mm[i + 7]);
            mix64(
                &mut a, &mut b, &mut c, &mut d, &mut e, &mut f, &mut g, &mut h,
            );
            self.mm[i] = a;
            self.mm[i + 1] = b;
            self.mm[i + 2] = c;
            self.mm[i + 3] = d;
            self.mm[i + 4] = e;
            self.mm[i + 5] = f;
            self.mm[i + 6] = g;
            self.mm[i + 7] = h;
        }
        self.isaac64();
    }

    fn isaac64(&mut self) {
        self.cc = self.cc.wrapping_add(1);
        self.bb = self.bb.wrapping_add(self.cc);
        for i in 0..256 {
            self.aa = match i % 4 {
                0 => !(self.aa ^ (self.aa << 21)),
                1 => self.aa ^ (self.aa >> 5),
                2 => self.aa ^ (self.aa << 12),
                _ => self.aa ^ (self.aa >> 33),
            };
            self.aa = self.aa.wrapping_add(self.mm[(i + 128) % 256]);
            let x = self.mm[i];
            let y = self.mm[((x >> 3) & 255) as usize]
                .wrapping_add(self.aa)
                .wrapping_add(self.bb);
            self.mm[i] = y;
            self.bb = self.mm[((y >> 11) & 255) as usize].wrapping_add(x);
            self.seed[i] = self.bb;
        }
    }
}

fn mix64(
    a: &mut u64,
    b: &mut u64,
    c: &mut u64,
    d: &mut u64,
    e: &mut u64,
    f: &mut u64,
    g: &mut u64,
    h: &mut u64,
) {
    *a = a.wrapping_sub(*e);
    *f ^= *h >> 9;
    *h = h.wrapping_add(*a);
    *b = b.wrapping_sub(*f);
    *g ^= *a << 9;
    *a = a.wrapping_add(*b);
    *c = c.wrapping_sub(*g);
    *h ^= *b >> 23;
    *b = b.wrapping_add(*c);
    *d = d.wrapping_sub(*h);
    *a ^= *c << 15;
    *c = c.wrapping_add(*d);
    *e = e.wrapping_sub(*a);
    *b ^= *d >> 14;
    *d = d.wrapping_add(*e);
    *f = f.wrapping_sub(*b);
    *c ^= *e << 20;
    *e = e.wrapping_add(*f);
    *g = g.wrapping_sub(*c);
    *d ^= *f >> 17;
    *f = f.wrapping_add(*g);
    *h = h.wrapping_sub(*d);
    *e ^= *g << 14;
    *g = g.wrapping_add(*h);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_relative_dir() {
        assert_eq!(sanitize_relative_dir("foo/bar").unwrap(), "foo/bar");
        assert!(sanitize_relative_dir("../foo").is_err());
    }

    #[test]
    fn test_isaac_roundtrip_decrypt() {
        let mut data = vec![1_u8; 200000];
        let original = data.clone();
        decrypt_in_place(&mut data, DEFAULT_ENC_LEN, 123456);
        decrypt_in_place(&mut data, DEFAULT_ENC_LEN, 123456);
        assert_eq!(data, original);
    }
}
