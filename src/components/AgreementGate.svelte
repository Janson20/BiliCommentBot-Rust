<script>
  import { createEventDispatcher } from "svelte";
  import LegalDocument from "./LegalDocument.svelte";
  import { getConfig, saveConfig, quitApp } from "../lib/api.js";
  import { showToast } from "../lib/stores.js";
  import { LEGAL_VERSION } from "../lib/legal.js";

  const dispatch = createEventDispatcher();

  let agreed = false;
  let saving = false;
  let confirmingQuit = false;
  let quitting = false;

  async function accept() {
    if (!agreed || saving) return;
    saving = true;
    try {
      const cfg = await getConfig();
      if (!cfg.app) cfg.app = {};
      cfg.app.agreement_version = LEGAL_VERSION;
      await saveConfig(cfg);
      dispatch("accepted");
    } catch (e) {
      showToast("error", "保存同意状态失败: " + e);
    }
    saving = false;
  }

  async function quit() {
    if (quitting) return;
    quitting = true;
    try {
      await quitApp();
    } catch (e) {
      showToast("error", "退出失败: " + e);
      quitting = false;
    }
  }
</script>

<div class="gate-screen">
  <div class="gate-card" role="dialog" aria-modal="true" aria-labelledby="gate-title">
    <header class="gate-header">
      <h1 id="gate-title">欢迎使用 BiliCommentBot-RS</h1>
      <p>首次使用前，请仔细阅读并同意以下《用户协议》与《隐私政策》。</p>
    </header>

    <div class="gate-legal">
      <LegalDocument initialTab="terms" />
    </div>

    {#if confirmingQuit}
      <div class="gate-footer decline">
        <p class="decline-text">
          不同意《用户协议》与《隐私政策》将无法使用本软件。确定要退出程序吗？
        </p>
        <div class="gate-actions">
          <button
            type="button"
            class="btn-secondary"
            on:click={() => (confirmingQuit = false)}
            disabled={quitting}
          >
            返回查看
          </button>
          <button type="button" class="btn-danger" on:click={quit} disabled={quitting}>
            {quitting ? "正在退出..." : "退出程序"}
          </button>
        </div>
      </div>
    {:else}
      <footer class="gate-footer">
        <label class="agree-row">
          <input type="checkbox" bind:checked={agreed} disabled={saving} />
          <span>我已阅读并同意《用户协议》与《隐私政策》</span>
        </label>
        <div class="gate-actions">
          <button
            type="button"
            class="btn-secondary"
            on:click={() => (confirmingQuit = true)}
            disabled={saving}
          >
            不同意
          </button>
          <button
            type="button"
            class="btn-primary"
            on:click={accept}
            disabled={!agreed || saving}
          >
            {saving ? "正在保存..." : "同意并继续"}
          </button>
        </div>
      </footer>
    {/if}
  </div>
</div>

<style>
  .gate-screen {
    position: fixed;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    background: #1a1a2e;
  }
  .gate-card {
    display: flex;
    flex-direction: column;
    width: min(820px, 100%);
    height: min(88vh, 760px);
    padding: 20px 22px;
    border: 1px solid #1e3a5f;
    border-radius: 14px;
    background: #16213e;
    box-shadow: 0 18px 48px rgba(0, 0, 0, 0.35);
  }
  .gate-header {
    flex-shrink: 0;
    margin-bottom: 12px;
  }
  .gate-header h1 {
    font-size: 1.2rem;
    color: #00b4d8;
    margin-bottom: 4px;
  }
  .gate-header p {
    font-size: 0.83rem;
    color: #8aa0b8;
  }
  .gate-legal {
    flex: 1;
    min-height: 0;
  }
  .gate-footer {
    flex-shrink: 0;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
    flex-wrap: wrap;
    margin-top: 14px;
  }
  .gate-footer.decline {
    flex-direction: column;
    align-items: stretch;
    gap: 10px;
  }
  .decline-text {
    font-size: 0.83rem;
    color: #f0d68a;
    line-height: 1.6;
  }
  .agree-row {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 0.86rem;
    color: #e0e8f0;
    cursor: pointer;
    user-select: none;
  }
  .agree-row input[type="checkbox"] {
    width: 16px;
    height: 16px;
    accent-color: #00b4d8;
    cursor: pointer;
  }
  .gate-actions {
    display: flex;
    gap: 10px;
    margin-left: auto;
  }
  .btn-primary,
  .btn-secondary,
  .btn-danger {
    padding: 9px 20px;
    border-radius: 6px;
    font-size: 0.86rem;
    font-weight: 600;
    cursor: pointer;
  }
  .btn-primary {
    border: none;
    background: #00b4d8;
    color: #fff;
  }
  .btn-primary:hover:not(:disabled) {
    opacity: 0.9;
  }
  .btn-primary:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }
  .btn-secondary {
    border: 1px solid #1e3a5f;
    background: #0d1b2a;
    color: #b0c4de;
    font-weight: 400;
  }
  .btn-secondary:hover:not(:disabled) {
    background: #1e3a5f;
  }
  .btn-danger {
    border: none;
    background: #c0392b;
    color: #fff;
  }
  .btn-danger:hover:not(:disabled) {
    background: #e74c3c;
  }
  .btn-secondary:disabled,
  .btn-danger:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
</style>
