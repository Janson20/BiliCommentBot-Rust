//! 应用自动更新：状态机、版本检查、下载调度与安装程序启动。
//!
//! 流程：检查 GitHub Releases 最新版本 -> 比较 semver -> 读取 SHA256SUMS.txt
//! -> 安装包优先经 gh-proxy.com 下载，失败回退 GitHub 直连 -> 校验 SHA-256
//! -> 用户确认后启动安装程序并退出当前进程完成更新。
//! 仅 MSI / NSIS 安装版支持自动安装；开发模式或便携版只提示更新并打开发布页。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::utils::config::BundleType;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{Mutex, RwLock};

use crate::paths;
use crate::updater_download::{cleanup_update_files, download_from_mirror, verify_file_sha256};
use crate::updater_remote::{
    build_download_client, fetch_latest_update, mirror_display, proxy_url, release_asset_url,
    MIRROR_DIRECT, MIRROR_PROXY,
};

pub(super) const UPDATE_STATUS_EVENT: &str = "update-status";

pub const PHASE_IDLE: &str = "idle";
pub const PHASE_CHECKING: &str = "checking";
pub const PHASE_UP_TO_DATE: &str = "up_to_date";
pub const PHASE_AVAILABLE: &str = "available";
pub const PHASE_DOWNLOADING: &str = "downloading";
pub const PHASE_READY: &str = "ready";
pub const PHASE_INSTALLING: &str = "installing";
pub const PHASE_ERROR: &str = "error";

/// 返回给前端的更新包信息。
#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub version: String,
    pub tag: String,
    pub name: String,
    pub notes: String,
    pub published_at: Option<String>,
    pub release_url: String,
    pub asset_name: String,
    pub asset_size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub percent: Option<f64>,
}

/// 更新状态快照；每次变化都会通过 `update-status` 事件推送给前端。
#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatus {
    pub current_version: String,
    pub phase: String,
    pub update: Option<UpdateInfo>,
    pub progress: Option<UpdateProgress>,
    pub error: Option<String>,
    pub mirror: Option<String>,
    pub checked_at: Option<String>,
    pub can_install: bool,
}

#[derive(Debug, Clone)]
struct DownloadedUpdate {
    version: String,
    asset_name: String,
    sha256: String,
    path: PathBuf,
    mirror: String,
}

/// 更新运行时状态（由 `main` 通过 `app.manage` 注册为 `Arc<UpdateState>`）。
pub struct UpdateState {
    pub(super) status: RwLock<UpdateStatus>,
    downloaded: RwLock<Option<DownloadedUpdate>>,
    check_lock: Mutex<()>,
    download_lock: Mutex<()>,
    install_lock: Mutex<()>,
}

impl UpdateState {
    pub fn new() -> Self {
        Self {
            status: RwLock::new(UpdateStatus {
                current_version: env!("CARGO_PKG_VERSION").to_string(),
                phase: PHASE_IDLE.to_string(),
                update: None,
                progress: None,
                error: None,
                mirror: None,
                checked_at: None,
                can_install: supports_auto_install(),
            }),
            downloaded: RwLock::new(None),
            check_lock: Mutex::new(()),
            download_lock: Mutex::new(()),
            install_lock: Mutex::new(()),
        }
    }

    async fn snapshot(&self) -> UpdateStatus {
        self.status.read().await.clone()
    }
}

impl Default for UpdateState {
    fn default() -> Self {
        Self::new()
    }
}

fn current_bundle_type() -> Option<BundleType> {
    tauri::utils::platform::bundle_type()
}

fn supports_auto_install() -> bool {
    cfg!(windows)
        && matches!(
            current_bundle_type(),
            Some(BundleType::Msi | BundleType::Nsis)
        )
}

pub async fn get_status(state: &UpdateState) -> UpdateStatus {
    state.snapshot().await
}

async fn publish(app: &AppHandle, state: &UpdateState, status: UpdateStatus) -> UpdateStatus {
    *state.status.write().await = status.clone();
    let _ = app.emit(UPDATE_STATUS_EVENT, &status);
    status
}

fn now_text() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

fn full_progress(info: &UpdateInfo) -> UpdateProgress {
    UpdateProgress {
        downloaded: info.asset_size,
        total: (info.asset_size > 0).then_some(info.asset_size),
        percent: Some(100.0),
    }
}

pub(super) async fn emit_progress(
    app: &AppHandle,
    state: &UpdateState,
    downloaded: u64,
    total: Option<u64>,
) {
    let mut status = state.status.write().await;
    if status.phase != PHASE_DOWNLOADING {
        return;
    }
    let percent = total
        .filter(|value| *value > 0)
        .map(|value| ((downloaded as f64 / value as f64) * 100.0).clamp(0.0, 100.0));
    status.progress = Some(UpdateProgress {
        downloaded,
        total,
        percent,
    });
    let snapshot = status.clone();
    drop(status);
    let _ = app.emit(UPDATE_STATUS_EVENT, &snapshot);
}

/// 手动检查更新（也用于自动检查）：有新版时只更新到 `available` 状态，不自动下载。
pub async fn check_for_update(
    app: &AppHandle,
    state: &UpdateState,
) -> Result<UpdateStatus, String> {
    let _guard = state.check_lock.lock().await;
    let previous = state.snapshot().await;
    if matches!(
        previous.phase.as_str(),
        PHASE_DOWNLOADING | PHASE_INSTALLING
    ) {
        return Err("更新任务正在进行中，请稍候".to_string());
    }
    let mut checking = previous.clone();
    checking.phase = PHASE_CHECKING.to_string();
    checking.progress = None;
    checking.error = None;
    checking.mirror = None;
    publish(app, state, checking).await;

    match fetch_latest_update().await {
        Ok(Some(info)) => {
            let cached = state.downloaded.read().await.clone();
            let mut ready_mirror: Option<String> = None;
            if let Some(item) = cached {
                let expected_path = paths::updates_dir().join(&info.asset_name);
                if item.version == info.version
                    && item.sha256 == info.sha256
                    && item.asset_name == info.asset_name
                    && item.path == expected_path
                    && verify_file_sha256(&item.path, &item.sha256).await.is_ok()
                {
                    ready_mirror = Some(item.mirror);
                }
            }
            let mut next = previous.clone();
            let ready = ready_mirror.is_some();
            next.phase = if ready { PHASE_READY } else { PHASE_AVAILABLE }.to_string();
            next.progress = if ready {
                Some(full_progress(&info))
            } else {
                None
            };
            next.error = None;
            next.checked_at = Some(now_text());
            next.update = Some(info.clone());
            if ready {
                next.mirror = ready_mirror;
            } else {
                next.mirror = None;
                *state.downloaded.write().await = None;
                cleanup_update_files().await;
            }
            log::info!(
                "发现新版本 v{}（当前 v{}）",
                info.version,
                previous.current_version
            );
            Ok(publish(app, state, next).await)
        }
        Ok(None) => {
            *state.downloaded.write().await = None;
            cleanup_update_files().await;
            let mut next = previous.clone();
            next.phase = PHASE_UP_TO_DATE.to_string();
            next.update = None;
            next.progress = None;
            next.error = None;
            next.mirror = None;
            next.checked_at = Some(now_text());
            log::info!(
                "检查更新完成：当前已是最新版本 v{}",
                previous.current_version
            );
            Ok(publish(app, state, next).await)
        }
        Err(error) => {
            let keep_existing = matches!(previous.phase.as_str(), PHASE_READY | PHASE_AVAILABLE);
            let mut failed = previous.clone();
            if !keep_existing {
                failed.phase = PHASE_ERROR.to_string();
                failed.update = None;
                failed.mirror = None;
            }
            failed.progress = None;
            failed.error = Some(error.clone());
            publish(app, state, failed).await;
            log::warn!("检查更新失败: {}", error);
            Err(error)
        }
    }
}

/// 下载当前可用的更新包；优先 gh-proxy.com，失败自动回退 GitHub 直连。
pub async fn download_update(app: &AppHandle, state: &UpdateState) -> Result<UpdateStatus, String> {
    let _guard = state.download_lock.lock().await;
    let mut current = state.snapshot().await;
    if current.phase == PHASE_CHECKING {
        // 检查结束后再基于最新状态继续，避免与启动自动检查撞车时直接失败
        let check_guard = state.check_lock.lock().await;
        drop(check_guard);
        current = state.snapshot().await;
    }
    if matches!(current.phase.as_str(), PHASE_DOWNLOADING | PHASE_INSTALLING) {
        return Err("更新任务正在进行中，请稍候".to_string());
    }
    let info = current
        .update
        .clone()
        .ok_or_else(|| "当前没有可下载的更新，请先检查更新".to_string())?;
    let client = build_download_client()?;

    let cached = state.downloaded.read().await.clone();
    if let Some(item) = cached {
        if item.version == info.version
            && item.sha256 == info.sha256
            && item.asset_name == info.asset_name
            && verify_file_sha256(&item.path, &info.sha256).await.is_ok()
        {
            let mut ready = current.clone();
            ready.phase = PHASE_READY.to_string();
            ready.error = None;
            ready.mirror = Some(item.mirror);
            ready.progress = Some(full_progress(&info));
            return Ok(publish(app, state, ready).await);
        }
    }
    *state.downloaded.write().await = None;

    let mut downloading = current.clone();
    downloading.phase = PHASE_DOWNLOADING.to_string();
    downloading.error = None;
    downloading.mirror = Some(MIRROR_PROXY.to_string());
    downloading.progress = Some(UpdateProgress {
        downloaded: 0,
        total: (info.asset_size > 0).then_some(info.asset_size),
        percent: Some(0.0),
    });
    publish(app, state, downloading.clone()).await;

    let dir = paths::updates_dir();
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        let message = format!("创建更新缓存目录失败: {}", e);
        let mut failed = downloading;
        failed.phase = PHASE_AVAILABLE.to_string();
        failed.progress = None;
        failed.mirror = None;
        failed.error = Some(message.clone());
        publish(app, state, failed).await;
        return Err(message);
    }
    let target = dir.join(&info.asset_name);
    let asset_url = release_asset_url(&info.tag, &info.asset_name);
    // 安装包下载优先走 gh-proxy.com，失败后回退 GitHub 官方地址。
    let candidates = [
        (MIRROR_PROXY, proxy_url(&asset_url)),
        (MIRROR_DIRECT, asset_url),
    ];
    let mut errors = Vec::new();
    for (mirror, url) in candidates {
        log::info!(
            "从 {} 下载更新包 v{}: {}",
            mirror_display(mirror),
            info.version,
            url
        );
        match download_from_mirror(&client, app, state, mirror, &url, &target, &info).await {
            Ok(()) => {
                *state.downloaded.write().await = Some(DownloadedUpdate {
                    version: info.version.clone(),
                    asset_name: info.asset_name.clone(),
                    sha256: info.sha256.clone(),
                    path: target.clone(),
                    mirror: mirror.to_string(),
                });
                let mut ready = downloading;
                ready.phase = PHASE_READY.to_string();
                ready.error = None;
                ready.mirror = Some(mirror.to_string());
                ready.progress = Some(full_progress(&info));
                log::info!(
                    "更新包 v{} 下载完成并通过校验（来源: {}）",
                    info.version,
                    mirror_display(mirror)
                );
                return Ok(publish(app, state, ready).await);
            }
            Err(e) => {
                log::warn!("从 {} 下载更新包失败: {}", mirror_display(mirror), e);
                errors.push(format!("{}: {}", mirror_display(mirror), e));
            }
        }
    }
    let message = format!("更新包下载失败：{}", errors.join("；"));
    let mut failed = downloading;
    failed.phase = PHASE_AVAILABLE.to_string();
    failed.progress = None;
    failed.mirror = None;
    failed.error = Some(message.clone());
    publish(app, state, failed).await;
    Err(message)
}

fn spawn_installer(path: &Path) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("自动安装仅支持 Windows".to_string());
    }
    match current_bundle_type() {
        Some(BundleType::Nsis) => std::process::Command::new(path)
            .args(["/P", "/UPDATE", "/R", "/ARGS"])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("启动安装程序失败: {}", e)),
        Some(BundleType::Msi) => {
            let msiexec = std::env::var("SystemRoot")
                .map(|root| PathBuf::from(root).join("System32").join("msiexec.exe"))
                .unwrap_or_else(|_| PathBuf::from("msiexec.exe"));
            std::process::Command::new(msiexec)
                .arg("/i")
                .arg(path)
                .args(["/passive", "/promptrestart", "AUTOLAUNCHAPP=True"])
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("启动 MSI 安装程序失败: {}", e))
        }
        _ => Err("当前运行方式不支持自动安装，请前往 GitHub Releases 手动下载安装包".to_string()),
    }
}

/// 再次校验安装包后启动安装程序；成功后延迟退出当前进程，由安装程序重启应用。
pub async fn install_update(app: &AppHandle, state: &UpdateState) -> Result<UpdateStatus, String> {
    let _guard = state.install_lock.lock().await;
    let current = state.snapshot().await;
    if current.phase == PHASE_INSTALLING {
        return Err("安装程序已启动，请稍候".to_string());
    }
    if current.phase != PHASE_READY {
        return Err("更新包尚未下载完成，请先下载更新".to_string());
    }
    if !current.can_install {
        return Err(
            "当前运行方式不支持自动安装，请前往 GitHub Releases 手动下载安装包".to_string(),
        );
    }
    let info = current
        .update
        .clone()
        .ok_or_else(|| "更新信息缺失，请重新检查更新".to_string())?;
    let item = state
        .downloaded
        .read()
        .await
        .clone()
        .ok_or_else(|| "未找到已下载的更新包，请重新下载".to_string())?;
    let expected_path = paths::updates_dir().join(&info.asset_name);
    if item.path != expected_path
        || item.version != info.version
        || item.sha256 != info.sha256
        || item.asset_name != info.asset_name
    {
        return Err("已下载的更新包与当前版本信息不一致，请重新检查更新".to_string());
    }
    if let Err(error) = verify_file_sha256(&item.path, &info.sha256).await {
        *state.downloaded.write().await = None;
        let _ = tokio::fs::remove_file(&item.path).await;
        let mut reset = current.clone();
        reset.phase = PHASE_AVAILABLE.to_string();
        reset.progress = None;
        reset.mirror = None;
        reset.error = Some(format!("更新包校验失败，已删除，请重新下载：{}", error));
        publish(app, state, reset).await;
        return Err("更新包校验失败，请重新下载".to_string());
    }
    spawn_installer(&item.path)?;
    let mut installing = current;
    installing.phase = PHASE_INSTALLING.to_string();
    installing.error = None;
    let published = publish(app, state, installing).await;
    log::info!(
        "已启动 v{} 安装程序（{}），应用即将退出以完成更新",
        info.version,
        item.path.display()
    );
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(600)).await;
        handle.exit(0);
    });
    Ok(published)
}

/// 启动后自动检查更新；发现新版本时自动下载（下载优先 gh-proxy.com）。
pub fn spawn_auto_check(app: AppHandle, state: Arc<UpdateState>) {
    tauri::async_runtime::spawn(async move {
        if !state.snapshot().await.can_install {
            log::debug!("当前运行方式不支持自动安装更新，跳过启动自动检查");
            return;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        let auto_update = app
            .try_state::<crate::config::AppConfig>()
            .map(|cfg| cfg.get().app.auto_update)
            .unwrap_or(true);
        if !auto_update {
            log::info!("[app] auto_update = false，跳过启动自动检查更新");
            return;
        }
        log::info!("正在自动检查更新");
        match check_for_update(&app, &state).await {
            Ok(status) if status.phase == PHASE_AVAILABLE => {
                let version = status
                    .update
                    .as_ref()
                    .map(|info| info.version.clone())
                    .unwrap_or_default();
                log::info!("发现新版本 v{}，开始自动下载（优先 gh-proxy.com）", version);
                if let Err(e) = download_update(&app, &state).await {
                    log::warn!("自动下载更新失败: {}", e);
                }
            }
            Ok(status) => log::info!("自动检查更新结束: {}", status.phase),
            Err(e) => log::warn!("自动检查更新失败: {}", e),
        }
    });
}
