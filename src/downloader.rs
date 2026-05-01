use anyhow::{anyhow, bail, Context, Result};
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc, Arc,
};
use std::thread;
use std::time::Duration;

const CHUNK_SIZE: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub enum DownloadEvent {
    Started {
        id: u64,
        total_bytes: Option<u64>,
    },
    Progress {
        id: u64,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Paused {
        id: u64,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Completed {
        id: u64,
        path: PathBuf,
        total_bytes: Option<u64>,
    },
    Failed {
        id: u64,
        error: String,
    },
}

#[derive(Clone)]
pub struct DownloadHandle {
    cancel: Arc<AtomicBool>,
}

impl DownloadHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

#[derive(Clone)]
struct RemoteInfo {
    total_bytes: Option<u64>,
    accepts_ranges: bool,
}

pub fn spawn_download(
    id: u64,
    url: String,
    destination: PathBuf,
    segments: usize,
) -> (DownloadHandle, mpsc::Receiver<DownloadEvent>) {
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let cancel_clone = cancel.clone();

    thread::spawn(move || {
        let result = run_download(
            id,
            &url,
            &destination,
            segments.max(1).min(5),
            cancel_clone,
            &tx,
        );

        if let Err(err) = result {
            let _ = tx.send(DownloadEvent::Failed {
                id,
                error: err.to_string(),
            });
        }
    });

    (DownloadHandle { cancel }, rx)
}

fn run_download(
    id: u64,
    url: &str,
    destination: &Path,
    segments: usize,
    cancel: Arc<AtomicBool>,
    tx: &mpsc::Sender<DownloadEvent>,
) -> Result<()> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("创建目录失败: {}", parent.display()))?;
    }

    let client = Client::builder()
        .user_agent("VideoUnbox/0.1.0")
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build()
        .context("构建下载客户端失败")?;

    let info = inspect_remote(&client, url).unwrap_or(RemoteInfo {
        total_bytes: None,
        accepts_ranges: false,
    });

    let _ = tx.send(DownloadEvent::Started {
        id,
        total_bytes: info.total_bytes,
    });

    if info.accepts_ranges && info.total_bytes.unwrap_or(0) > 2 * 1024 * 1024 {
        segmented_download(id, &client, url, destination, info, segments, cancel, tx)
    } else {
        single_download(id, &client, url, destination, info, cancel, tx)
    }
}

fn inspect_remote(client: &Client, url: &str) -> Result<RemoteInfo> {
    let response = client.head(url).send().context("HEAD 请求失败")?;
    let headers = response.headers();
    let total_bytes = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let accepts_ranges = headers
        .get(ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_ascii_lowercase().contains("bytes"))
        .unwrap_or(false);

    Ok(RemoteInfo {
        total_bytes,
        accepts_ranges,
    })
}

fn single_download(
    id: u64,
    client: &Client,
    url: &str,
    destination: &Path,
    info: RemoteInfo,
    cancel: Arc<AtomicBool>,
    tx: &mpsc::Sender<DownloadEvent>,
) -> Result<()> {
    let part_path = destination.with_extension("part");
    let downloaded = Arc::new(AtomicU64::new(
        fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0),
    ));
    let mut request = client.get(url);
    let existing = downloaded.load(Ordering::SeqCst);
    if existing > 0 {
        request = request.header(RANGE, format!("bytes={existing}-"));
    }

    let mut response = request.send().context("下载请求失败")?;
    if !(response.status().is_success() || response.status().as_u16() == 206) {
        bail!("下载失败: HTTP {}", response.status().as_u16());
    }

    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&part_path)
        .with_context(|| format!("打开临时文件失败: {}", part_path.display()))?;

    copy_response(
        id,
        &mut response,
        &mut file,
        downloaded.clone(),
        info.total_bytes,
        cancel.clone(),
        tx,
    )?;

    if cancel.load(Ordering::SeqCst) {
        let _ = tx.send(DownloadEvent::Paused {
            id,
            downloaded_bytes: downloaded.load(Ordering::SeqCst),
            total_bytes: info.total_bytes,
        });
        return Ok(());
    }

    fs::rename(&part_path, destination)
        .with_context(|| format!("写入目标文件失败: {}", destination.display()))?;

    let _ = tx.send(DownloadEvent::Completed {
        id,
        path: destination.to_path_buf(),
        total_bytes: info.total_bytes,
    });
    Ok(())
}

fn segmented_download(
    id: u64,
    client: &Client,
    url: &str,
    destination: &Path,
    info: RemoteInfo,
    segments: usize,
    cancel: Arc<AtomicBool>,
    tx: &mpsc::Sender<DownloadEvent>,
) -> Result<()> {
    let total = info
        .total_bytes
        .ok_or_else(|| anyhow!("分段下载缺少文件大小"))?;
    let parts_dir = destination.with_extension("parts");
    fs::create_dir_all(&parts_dir)
        .with_context(|| format!("创建分段目录失败: {}", parts_dir.display()))?;

    let downloaded = Arc::new(AtomicU64::new(0));
    for index in 0..segments {
        let part_path = segment_path(&parts_dir, index);
        if let Ok(meta) = fs::metadata(part_path) {
            downloaded.fetch_add(meta.len(), Ordering::SeqCst);
        }
    }

    let mut handles = Vec::new();
    let segment_span = total.div_ceil(segments as u64);

    for index in 0..segments {
        let part_start = segment_span * index as u64;
        if part_start >= total {
            continue;
        }
        let part_end = (part_start + segment_span - 1).min(total - 1);
        let part_path = segment_path(&parts_dir, index);
        let client = client.clone();
        let url = url.to_string();
        let cancel = cancel.clone();
        let tx = tx.clone();
        let downloaded = downloaded.clone();

        handles.push(thread::spawn(move || -> Result<()> {
            download_segment(
                id,
                &client,
                &url,
                part_start,
                part_end,
                &part_path,
                downloaded,
                Some(total),
                cancel,
                &tx,
            )
        }));
    }

    for handle in handles {
        match handle.join() {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(err),
            Err(_) => return Err(anyhow!("分段下载线程异常退出")),
        }
    }

    if cancel.load(Ordering::SeqCst) {
        let _ = tx.send(DownloadEvent::Paused {
            id,
            downloaded_bytes: downloaded.load(Ordering::SeqCst),
            total_bytes: Some(total),
        });
        return Ok(());
    }

    let merged_path = destination.with_extension("downloading");
    let mut merged = File::create(&merged_path)
        .with_context(|| format!("创建合并文件失败: {}", merged_path.display()))?;
    for index in 0..segments {
        let part_path = segment_path(&parts_dir, index);
        if !part_path.exists() {
            continue;
        }
        let mut part = File::open(&part_path)
            .with_context(|| format!("打开分段文件失败: {}", part_path.display()))?;
        std::io::copy(&mut part, &mut merged)
            .with_context(|| format!("合并分段文件失败: {}", part_path.display()))?;
    }

    fs::rename(&merged_path, destination)
        .with_context(|| format!("写入目标文件失败: {}", destination.display()))?;
    let _ = fs::remove_dir_all(&parts_dir);

    let _ = tx.send(DownloadEvent::Completed {
        id,
        path: destination.to_path_buf(),
        total_bytes: Some(total),
    });
    Ok(())
}

fn download_segment(
    id: u64,
    client: &Client,
    url: &str,
    start: u64,
    end: u64,
    part_path: &Path,
    downloaded: Arc<AtomicU64>,
    total_bytes: Option<u64>,
    cancel: Arc<AtomicBool>,
    tx: &mpsc::Sender<DownloadEvent>,
) -> Result<()> {
    let existing = fs::metadata(part_path).map(|m| m.len()).unwrap_or(0);
    let resume_start = start + existing;
    if resume_start > end {
        return Ok(());
    }

    let range = format!("bytes={resume_start}-{end}");
    let mut response = client
        .get(url)
        .header(RANGE, range)
        .send()
        .context("分段请求失败")?;

    if !(response.status().is_success() || response.status().as_u16() == 206) {
        bail!("分段下载失败: HTTP {}", response.status().as_u16());
    }

    if let Some(content_range) = response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
    {
        if !content_range.contains('/') {
            bail!("服务端不支持分段响应");
        }
    }

    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(part_path)
        .with_context(|| format!("打开分段文件失败: {}", part_path.display()))?;

    copy_response(
        id,
        &mut response,
        &mut file,
        downloaded,
        total_bytes,
        cancel,
        tx,
    )
}

fn copy_response(
    id: u64,
    response: &mut reqwest::blocking::Response,
    file: &mut File,
    downloaded: Arc<AtomicU64>,
    total_bytes: Option<u64>,
    cancel: Arc<AtomicBool>,
    tx: &mpsc::Sender<DownloadEvent>,
) -> Result<()> {
    let mut buffer = vec![0u8; CHUNK_SIZE];
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }

        let read = response.read(&mut buffer).context("读取下载流失败")?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read]).context("写入文件失败")?;
        let current = downloaded.fetch_add(read as u64, Ordering::SeqCst) + read as u64;
        let _ = tx.send(DownloadEvent::Progress {
            id,
            downloaded_bytes: current,
            total_bytes,
        });
    }
    file.flush().ok();
    Ok(())
}

fn segment_path(dir: &Path, index: usize) -> PathBuf {
    dir.join(format!("segment-{index:02}.part"))
}
