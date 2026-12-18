<script>
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { updateStatus, showToast } from "../lib/stores.js";
  import { downloadUpdate, installUpdate } from "../lib/api.js";

  let dismissedVersion = "";
  let busy = false;

  $: status = $updateStatus || {};
  $: phase = status.phase || "idle";
  $: update = status.update || null;
  $: progress = status.progress || null;
  $: canInstall = status.can_install === true;
  $: mirrorLabel =
    status.mirror === "gh-proxy.com"
      ? "gh-proxy.com 镜像"
      : status.mirror === "github.com"
        ? "GitHub 直连"
        : "";
  $: percent =
    progress?.percent != null
      ? Math.max(0, Math.min(100, Math.round(progress.percent)))
      : null;
  $: visible =
    !!update &&
    ["available", "downloading", "ready", "installing"].includes(phase) &&
    dismissedVersion !== update.version;

  function formatSize(bytes) {
    const n = Number(bytes) || 0;
    if (n < 1024) return `${n} B`;
    if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
    return `${(n / 1024 / 1024).toFixed(2)} MB`;
  }

  async function handleDownload() {
    if (busy) return;
    busy = true;
    try {
      await downloadUpdate();
    } catch (e) {
      showToast("error", "下载更新失败: " + e);
    }
    busy = false;
  }

  async function handleInstall() {
    if (busy) return;
    busy = true;
    try {
      await installUpdate();
      showToast("info", "正在重启并安装更新...");
    } catch (e) {
      showToast("error", "安装更新失败: " + e);
      busy = false;
    }
  }

  async function handleOpenRelease() {
    if (!update?.release_url) return;
    try {
      await openUrl(update.release_url);
    } catch (e) {
      showToast("error", "打开发布页面失败: " + e);
    }
  }

  function dismiss() {
    if (update) dismissedVersion = update.version;
  }
</script>

{#if visible}
  <div class="update-banner" class:ready={phase === "ready"} role="status">
    <div class="update-head">
      <strong>
        {#if phase === "available"}发现新版本 v{update.version}
        {:else if phase === "downloading"}正在下载新版本 v{update.version}
        {:else if phase === "ready"}新版本 v{update.version} 已下载并通过校验
        {:else if phase === "installing"}正在重启并安装 v{update.version}
        {/if}
      </strong>
      {#if phase === "downloading" && percent !== null}
        <span class="update-percent">{percent}%</span>
      {/if}
    </div>

    {#if phase === "downloading"}
      <div class="progress-track">
        <div class="progress-fill" style="width: {percent ?? 0}%"></div>
      </div>
      <div class="update-meta">
        {#if mirrorLabel}<span>下载来源：{mirrorLabel}</span>{/if}
        {#if progress?.total}
          <span>{formatSize(progress.downloaded)} / {formatSize(progress.total)}</span>
        {/if}
      </div>
    {:else if phase === "ready"}
      <div class="update-meta">
        安装包已通过 SHA-256 校验{#if mirrorLabel}（来源：{mirrorLabel}）{/if}。点击「重启并安装」后程序会自动退出并重新启动，配置与历史不受影响。
      </div>
    {:else if phase === "available"}
      <div class="update-meta">
        {#if !canInstall}
          当前运行方式不支持自动安装，请前往 GitHub Releases 手动下载安装包。
        {:else}
          新版本已发布，可立即下载安装包（优先使用 gh-proxy.com 镜像，失败自动回退 GitHub 直连）。
        {/if}
      </div>
      {#if status.error}
        <div class="update-error">{status.error}</div>
      {/if}
    {:else if phase === "installing"}
      <div class="update-meta">安装程序启动后本窗口会自动关闭，安装完成将重新打开程序。</div>
    {/if}

    {#if phase !== "installing"}
      <div class="update-actions">
        {#if !canInstall}
          <button class="btn-primary" on:click={handleOpenRelease}>打开发布页面</button>
        {:else if phase === "available"}
          <button class="btn-primary" on:click={handleDownload} disabled={busy}>
            {busy ? "正在启动下载..." : status.error ? "重试下载" : "下载更新"}
          </button>
        {:else if phase === "ready"}
          <button class="btn-primary" on:click={handleInstall} disabled={busy}>
            {busy ? "正在启动安装程序..." : "重启并安装"}
          </button>
        {/if}
        <button class="btn-link" on:click={dismiss} disabled={busy}>稍后</button>
      </div>
    {/if}
  </div>
{/if}

<style>
  .update-banner {
    padding: 12px 14px; margin-bottom: 16px;
    border: 1px solid #1e5f7a; border-radius: 10px;
    background: #102a3a; color: #cfe8f3;
    font-size: 0.85rem; line-height: 1.5;
  }
  .update-banner.ready { border-color: #1f6b4a; background: #102a22; color: #c9ecd9; }
  .update-head { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
  .update-head strong { font-size: 0.9rem; }
  .update-percent { color: #00b4d8; font-weight: 600; font-variant-numeric: tabular-nums; }
  .update-meta { margin-top: 4px; color: #9bb8c8; font-size: 0.8rem; }
  .update-meta span + span { margin-left: 10px; }
  .update-error { margin-top: 6px; color: #f0a0a0; font-size: 0.8rem; word-break: break-word; }
  .update-actions { display: flex; align-items: center; gap: 10px; margin-top: 10px; }
  .progress-track {
    height: 6px; margin-top: 8px; border-radius: 3px; overflow: hidden;
    background: #0a1a26; border: 1px solid #1e3a5f;
  }
  .progress-fill { height: 100%; background: #00b4d8; transition: width 0.2s linear; }
  .btn-primary {
    padding: 6px 14px; border: none; border-radius: 6px;
    background: #00b4d8; color: #fff; font-weight: 600; font-size: 0.82rem; cursor: pointer;
  }
  .btn-primary:hover { opacity: 0.9; }
  .btn-primary:disabled { opacity: 0.5; cursor: not-allowed; }
  .btn-link {
    padding: 6px 10px; border: none; background: transparent;
    color: #9bb8c8; font-size: 0.82rem; cursor: pointer;
  }
  .btn-link:hover { color: #e0e8f0; }
  .btn-link:disabled { opacity: 0.5; cursor: not-allowed; }
</style>
