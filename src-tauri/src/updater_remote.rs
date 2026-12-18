//! 更新源访问：GitHub Releases Atom 订阅、SHA256SUMS.txt 校验值以及下载镜像地址。
//!
//! 版本发现不使用 GitHub REST API：未认证 API 每个出口 IP 每小时仅 60 次，
//! 经镜像访问时容易因共享出口 IP 被限流（HTTP 403）。Releases Atom 订阅没有这一限制，
//! 安装包文件名与 SHA-256 则来自随发布上传的 `SHA256SUMS.txt`。

use std::time::Duration;

use semver::Version;
use tauri::utils::config::BundleType;

use crate::updater::UpdateInfo;

const REPO_OWNER: &str = "Janson20";
const REPO_NAME: &str = "BiliCommentBot-Rust";
const GITHUB_BASE: &str = "https://github.com";
const GH_PROXY_PREFIX: &str = "https://gh-proxy.com/";
const CHECKSUMS_ASSET: &str = "SHA256SUMS.txt";
const USER_AGENT: &str = concat!(
    "BiliCommentBot-RS/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/Janson20/BiliCommentBot-Rust)"
);
const MAX_METADATA_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: usize = 1024 * 1024;
const METADATA_TIMEOUT: Duration = Duration::from_secs(15);
const CHECKSUM_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);

pub(super) const MIRROR_PROXY: &str = "gh-proxy.com";
pub(super) const MIRROR_DIRECT: &str = "github.com";
pub(super) const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone)]
struct ReleaseEntry {
    tag: String,
    title: String,
    updated: Option<String>,
    notes: String,
}

#[derive(Debug, Clone)]
struct ChecksumEntry {
    name: String,
    sha256: String,
}

pub(super) fn mirror_display(mirror: &str) -> &'static str {
    if mirror == MIRROR_PROXY {
        "gh-proxy.com 镜像"
    } else {
        "GitHub 直连"
    }
}

pub(super) fn proxy_url(original: &str) -> String {
    format!("{}{}", GH_PROXY_PREFIX, original)
}

pub(super) fn release_asset_url(tag: &str, asset_name: &str) -> String {
    format!(
        "{}/{}/{}/releases/download/{}/{}",
        GITHUB_BASE,
        REPO_OWNER,
        REPO_NAME,
        urlencoding::encode(tag),
        urlencoding::encode(asset_name)
    )
}

fn release_page_url(tag: &str) -> String {
    format!(
        "{}/{}/{}/releases/tag/{}",
        GITHUB_BASE,
        REPO_OWNER,
        REPO_NAME,
        urlencoding::encode(tag)
    )
}

fn releases_atom_url() -> String {
    format!("{}/{}/{}/releases.atom", GITHUB_BASE, REPO_OWNER, REPO_NAME)
}

pub(super) fn build_download_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .map_err(|e| format!("创建更新下载客户端失败: {}", e))
}

pub(super) fn summarize_error_body(body: &str) -> String {
    let head: String = body.chars().take(800).collect();
    let collapsed = head.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        "空响应".to_string()
    } else {
        truncate_chars(&collapsed, 200)
    }
}

pub(super) fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str("...");
    out
}

fn validate_tag(tag: &str) -> Result<(), String> {
    let valid = !tag.is_empty()
        && tag.len() <= 64
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if valid {
        Ok(())
    } else {
        Err(format!("发布标签格式不合法: {}", tag))
    }
}

fn validate_asset_name(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if valid {
        Ok(())
    } else {
        Err(format!("安装包文件名不合法: {}", name))
    }
}

fn xml_unescape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let mut consumed = false;
        if let Some(end) = after.find(';') {
            let entity = &after[1..end];
            let decoded = match entity {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\u{27}'),
                "nbsp" => Some(' '),
                _ => {
                    let code = if let Some(hex) = entity
                        .strip_prefix("#x")
                        .or_else(|| entity.strip_prefix("#X"))
                    {
                        u32::from_str_radix(hex, 16).ok()
                    } else if let Some(dec) = entity.strip_prefix('#') {
                        dec.parse::<u32>().ok()
                    } else {
                        None
                    };
                    code.and_then(char::from_u32)
                }
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[end + 1..];
                consumed = true;
            }
        }
        if !consumed {
            out.push('&');
            rest = &after[1..];
        }
    }
    out.push_str(rest);
    out
}

fn extract_tag_text<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open_prefix = format!("<{}", tag);
    let start = text.find(&open_prefix)?;
    let open_end = start + text[start..].find('>')?;
    let content_start = open_end + 1;
    let close = format!("</{}>", tag);
    let content_end = content_start + text[content_start..].find(&close)?;
    Some(&text[content_start..content_end])
}

fn extract_link_href(entry: &str) -> Option<String> {
    let start = entry.find("<link")?;
    let end = start + entry[start..].find('>')?;
    let tag = &entry[start..end];
    let href_pos = tag.find("href=")?;
    let after = &tag[href_pos + 5..];
    let rest = after.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(xml_unescape(&rest[..end]))
}

fn html_to_text(html: &str) -> String {
    let spaced = html
        .replace("<li>", "- ")
        .replace("</li>", "\n")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n")
        .replace("</h1>", "\n")
        .replace("</h2>", "\n")
        .replace("</h3>", "\n");
    let mut text = String::with_capacity(spaced.len());
    let mut in_tag = false;
    for ch in spaced.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(ch),
            _ => {}
        }
    }
    let decoded = xml_unescape(&text);
    let mut compact: Vec<&str> = Vec::new();
    for line in decoded.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            if compact.last().is_some_and(|last| !last.is_empty()) {
                compact.push("");
            }
        } else {
            compact.push(line);
        }
    }
    while compact.last().is_some_and(|line| line.is_empty()) {
        compact.pop();
    }
    truncate_chars(&compact.join("\n"), 4000)
}

fn parse_atom_entries(xml: &str) -> Result<Vec<ReleaseEntry>, String> {
    let mut entries = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<entry>") {
        let after = &rest[start + "<entry>".len()..];
        let Some(end) = after.find("</entry>") else {
            break;
        };
        let body = &after[..end];
        rest = &after[end + "</entry>".len()..];
        let Some(href) = extract_link_href(body) else {
            continue;
        };
        let Some(raw_tag) = href.split("/releases/tag/").nth(1) else {
            continue;
        };
        let tag = urlencoding::decode(raw_tag)
            .map(|value| value.into_owned())
            .unwrap_or_else(|_| raw_tag.to_string());
        let title = extract_tag_text(body, "title")
            .map(xml_unescape)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| tag.clone());
        let updated = extract_tag_text(body, "updated")
            .map(xml_unescape)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let notes = extract_tag_text(body, "content")
            .map(xml_unescape)
            .map(|value| html_to_text(&value))
            .unwrap_or_default();
        entries.push(ReleaseEntry {
            tag,
            title,
            updated,
            notes,
        });
    }
    Ok(entries)
}

fn parse_checksums(text: &str) -> Vec<ChecksumEntry> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let hash = hash.to_ascii_lowercase();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let name = name.trim_start_matches('*').to_string();
        entries.push(ChecksumEntry { name, sha256: hash });
    }
    entries
}

fn select_checksum_entry(
    entries: &[ChecksumEntry],
    bundle: Option<BundleType>,
) -> Option<&ChecksumEntry> {
    let find = |suffix: &str| {
        entries
            .iter()
            .find(|entry| entry.name.to_ascii_lowercase().ends_with(suffix))
    };
    if matches!(bundle, Some(BundleType::Msi)) {
        find(".msi")
    } else {
        find("-setup.exe").or_else(|| find("_x64.exe"))
    }
}

async fn fetch_limited_text(
    client: &reqwest::Client,
    url: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Result<String, String> {
    let response = client
        .get(url)
        .timeout(timeout)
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
    if let Some(length) = response.content_length() {
        if length > max_bytes as u64 {
            return Err("响应内容过大".to_string());
        }
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|e| format!("读取响应失败: {}", e))?;
    if bytes.len() > max_bytes {
        return Err("响应内容过大".to_string());
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| "响应不是有效的 UTF-8 文本".to_string())
}

async fn fetch_checksum_text(client: &reqwest::Client, tag: &str) -> Result<String, String> {
    let checksum_url = release_asset_url(tag, CHECKSUMS_ASSET);
    let direct_url = checksum_url.clone();
    let proxy_checksum_url = proxy_url(&checksum_url);
    log::debug!(
        "获取 {}（GitHub 直连 / gh-proxy.com 并发）",
        CHECKSUMS_ASSET
    );
    // 优先采用 GitHub 官方直连的结果；镜像请求同时进行，直连 5 秒内未完成或失败时
    // 直接采用镜像结果，避免直连被阻断时拖慢检查，也不让校验值完全依赖第三方代理。
    let proxy_client = client.clone();
    let proxy_task = tokio::spawn(async move {
        fetch_limited_text(
            &proxy_client,
            &proxy_checksum_url,
            CHECKSUM_TIMEOUT,
            MAX_CHECKSUM_BYTES,
        )
        .await
    });
    let direct_grace = Duration::from_secs(5);
    let direct_result = tokio::time::timeout(
        direct_grace,
        fetch_limited_text(client, &direct_url, CHECKSUM_TIMEOUT, MAX_CHECKSUM_BYTES),
    )
    .await;
    let direct_error = match direct_result {
        Ok(Ok(text)) => {
            proxy_task.abort();
            return Ok(text);
        }
        Ok(Err(e)) => format!("GitHub 直连: {}", e),
        Err(_) => "GitHub 直连: 请求超时".to_string(),
    };
    match proxy_task.await {
        Ok(Ok(text)) => Ok(text),
        Ok(Err(proxy_error)) => Err(format!(
            "获取 {} 失败：{}；gh-proxy.com 镜像: {}",
            CHECKSUMS_ASSET, direct_error, proxy_error
        )),
        Err(join_error) => Err(format!(
            "获取 {} 失败：{}；gh-proxy.com 镜像任务异常: {}",
            CHECKSUMS_ASSET, direct_error, join_error
        )),
    }
}

async fn fetch_latest_release() -> Result<Option<UpdateInfo>, String> {
    let client = build_download_client()?;
    let atom_url = releases_atom_url();
    let candidates = [
        (MIRROR_PROXY, proxy_url(&atom_url)),
        (MIRROR_DIRECT, atom_url),
    ];
    let mut errors = Vec::new();
    let mut feed: Option<String> = None;
    for (mirror, url) in candidates {
        log::debug!("获取 Releases 订阅（{}）: {}", mirror_display(mirror), url);
        match fetch_limited_text(&client, &url, METADATA_TIMEOUT, MAX_METADATA_BYTES).await {
            Ok(text) => {
                if !text.contains("<feed") {
                    errors.push(format!(
                        "{}: 返回内容不是有效的 Releases 订阅",
                        mirror_display(mirror)
                    ));
                    continue;
                }
                feed = Some(text);
                break;
            }
            Err(e) => errors.push(format!("{}: {}", mirror_display(mirror), e)),
        }
    }
    let Some(feed) = feed else {
        return Err(format!("无法获取最新发布信息：{}", errors.join("；")));
    };
    let entries = parse_atom_entries(&feed)?;
    let current_version = Version::parse(env!("CARGO_PKG_VERSION"))
        .map_err(|e| format!("无法解析当前版本号: {}", e))?;
    let mut best: Option<(Version, ReleaseEntry)> = None;
    for entry in entries {
        if validate_tag(&entry.tag).is_err() {
            continue;
        }
        let Ok(version) = Version::parse(entry.tag.trim_start_matches('v')) else {
            continue;
        };
        if version.pre.is_empty()
            && version > current_version
            && best
                .as_ref()
                .is_none_or(|(best_version, _)| version > *best_version)
        {
            best = Some((version, entry));
        }
    }
    let Some((version, entry)) = best else {
        return Ok(None);
    };
    let bundle = tauri::utils::platform::bundle_type();
    let checksum_text = fetch_checksum_text(&client, &entry.tag).await?;
    let checksum_entries = parse_checksums(&checksum_text);
    let selected = select_checksum_entry(&checksum_entries, bundle)
        .ok_or_else(|| format!("{} 中没有适用于当前安装方式的安装包记录", CHECKSUMS_ASSET))?;
    validate_asset_name(&selected.name)?;
    Ok(Some(UpdateInfo {
        version: version.to_string(),
        tag: entry.tag.clone(),
        name: entry.title,
        notes: entry.notes,
        published_at: entry.updated,
        release_url: release_page_url(&entry.tag),
        asset_name: selected.name.clone(),
        asset_size: 0,
        sha256: selected.sha256.clone(),
    }))
}

pub(super) async fn fetch_latest_update() -> Result<Option<UpdateInfo>, String> {
    fetch_latest_release().await
}
