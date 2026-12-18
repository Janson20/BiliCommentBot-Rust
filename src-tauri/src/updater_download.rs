//! 更新包下载与本地文件校验：流式写入、进度上报、SHA-256 校验与清理。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

use super::updater_remote::{summarize_error_body, MAX_DOWNLOAD_BYTES};
use crate::paths;
use crate::updater::{
    emit_progress, UpdateInfo, UpdateState, PHASE_DOWNLOADING, UPDATE_STATUS_EVENT,
};

fn part_path(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_os_string();
    name.push(".part");
    PathBuf::from(name)
}

pub(super) async fn verify_file_sha256(path: &Path, expected: &str) -> Result<(), String> {
    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(|e| format!("读取更新包信息失败: {}", e))?;
    if !metadata.is_file() || metadata.len() > MAX_DOWNLOAD_BYTES {
        return Err("更新包文件无效或体积异常".to_string());
    }
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| format!("读取更新包失败: {}", e))?;
    let actual = format!("{:x}", Sha256::digest(&bytes));
    if actual == expected {
        Ok(())
    } else {
        Err("SHA-256 不匹配".to_string())
    }
}

pub(super) async fn cleanup_update_files() {
    let dir = paths::updates_dir();
    if let Ok(mut entries) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let is_file = entry
                .file_type()
                .await
                .map(|kind| kind.is_file())
                .unwrap_or(false);
            if is_file {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        }
    }
}

async fn stream_to_file(
    app: &AppHandle,
    state: &UpdateState,
    response: reqwest::Response,
    part: &Path,
    total: Option<u64>,
) -> Result<(u64, String), String> {
    let mut file = tokio::fs::File::create(part)
        .await
        .map_err(|e| format!("创建临时文件失败: {}", e))?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("下载中断: {}", e))?;
        let chunk_len = chunk.len() as u64;
        downloaded = downloaded
            .checked_add(chunk_len)
            .ok_or_else(|| "安装包大小溢出".to_string())?;
        if downloaded > MAX_DOWNLOAD_BYTES {
            return Err("安装包大小超过安全上限".to_string());
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("写入更新包失败: {}", e))?;
        if total.is_some_and(|expected| downloaded >= expected)
            || last_emit.elapsed() >= Duration::from_millis(200)
        {
            last_emit = Instant::now();
            emit_progress(app, state, downloaded, total).await;
        }
    }
    file.flush()
        .await
        .map_err(|e| format!("刷新更新包文件失败: {}", e))?;
    file.sync_all()
        .await
        .map_err(|e| format!("更新包写入磁盘失败: {}", e))?;
    Ok((downloaded, format!("{:x}", hasher.finalize())))
}

/// 从指定镜像下载安装包到 `target`，全程校验大小与 SHA-256；失败时不留下半成品。
pub(super) async fn download_from_mirror(
    client: &reqwest::Client,
    app: &AppHandle,
    state: &UpdateState,
    mirror: &str,
    url: &str,
    target: &Path,
    info: &UpdateInfo,
) -> Result<(), String> {
    {
        let mut status = state.status.write().await;
        if status.phase == PHASE_DOWNLOADING {
            status.mirror = Some(mirror.to_string());
            status.error = None;
            status.progress = Some(crate::updater::UpdateProgress {
                downloaded: 0,
                total: (info.asset_size > 0).then_some(info.asset_size),
                percent: Some(0.0),
            });
            let snapshot = status.clone();
            drop(status);
            let _ = app.emit(UPDATE_STATUS_EVENT, &snapshot);
        }
    }
    let part = part_path(target);
    let _ = tokio::fs::remove_file(&part).await;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("请求失败: {}", e))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(format!(
            "HTTP {}: {}",
            status.as_u16(),
            summarize_error_body(&body)
        ));
    }
    let content_length = response.content_length();
    if let Some(length) = content_length {
        if length > MAX_DOWNLOAD_BYTES {
            return Err("安装包大小超过安全上限".to_string());
        }
        if info.asset_size > 0 && length != info.asset_size {
            return Err(format!(
                "服务器返回的文件大小（{} 字节）与发布记录（{} 字节）不一致",
                length, info.asset_size
            ));
        }
    }
    let total = content_length.or_else(|| (info.asset_size > 0).then_some(info.asset_size));
    let (downloaded, actual_sha256) = match stream_to_file(app, state, response, &part, total).await
    {
        Ok(result) => result,
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e);
        }
    };
    if let Some(expected) = content_length {
        if downloaded != expected {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(format!(
                "下载不完整：期望 {} 字节，实际 {} 字节",
                expected, downloaded
            ));
        }
    }
    if info.asset_size > 0 && downloaded != info.asset_size {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(format!(
            "安装包大小与发布记录不一致：期望 {} 字节，实际 {} 字节",
            info.asset_size, downloaded
        ));
    }
    if actual_sha256 != info.sha256 {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(format!(
            "SHA-256 校验失败（期望 {}，实际 {}）",
            info.sha256, actual_sha256
        ));
    }
    if target.exists() {
        if let Err(e) = tokio::fs::remove_file(target).await {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(format!("清理旧更新包失败: {}", e));
        }
    }
    if let Err(e) = tokio::fs::rename(&part, target).await {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(format!("保存更新包失败: {}", e));
    }
    emit_progress(app, state, downloaded, Some(downloaded)).await;
    Ok(())
}
