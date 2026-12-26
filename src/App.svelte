<script>
  import { listen } from "@tauri-apps/api/event";
  import { onMount, onDestroy } from "svelte";

  import Sidebar from "./components/Sidebar.svelte";
  import Toast from "./components/Toast.svelte";
  import UpdateBanner from "./components/UpdateBanner.svelte";
  import AgreementGate from "./components/AgreementGate.svelte";
  import Dashboard from "./pages/Dashboard.svelte";
  import Login from "./pages/Login.svelte";
  import Config from "./pages/Config.svelte";
  import Logs from "./pages/Logs.svelte";
  import History from "./pages/History.svelte";
  import Settings from "./pages/Settings.svelte";
  import Wizard from "./pages/Wizard.svelte";

  import {
    isRunning,
    botStats,
    appendLog,
    loginStatus,
    videos,
    showToast,
    updateStatus,
  } from "./lib/stores.js";
  import { currentRoute, navigate } from "./lib/router.js";
  import {
    verifyCookie,
    getConfig,
    getBotStatus,
    verifyPassword,
    getUpdateStatus,
  } from "./lib/api.js";
  import { isAiConfigured, isLoggedIn, needsSetupWizard } from "./lib/setup.js";
  import { isAgreementAccepted } from "./lib/legal.js";

  // null = 尚在检测（显示加载页，避免已配置用户看到向导闪现）
  let wizardDone = null;
  // 首次使用协议确认：null = 检测中，false = 需先同意，true = 已同意
  let agreementAccepted = null;
  let route = "/";           // 本地变量，绑定 store
  let unsubRoute = null;    // store 订阅取消函数
  let unlistenFn = null;    // event 取消函数
  let unlistenUpdateFn = null; // 更新状态事件取消函数

  // 密码锁屏
  let locked = false;
  let pwdInput = "";
  let unlocking = false;

  // 后端推送的提醒横幅（登录失效 / 连续失败等）
  let alertInfo = null;

  /// 兜底：手动填写的 Cookie 只落到 cookie 文件，配置里可能没有 bilibili.uid。
  /// 带超时，避免网络异常时长时间停在加载页。
  async function hasLiveLogin() {
    const timeout = new Promise((resolve) => setTimeout(() => resolve(null), 2000));
    try {
      const result = await Promise.race([verifyCookie(), timeout]);
      if (result?.valid) {
        loginStatus.set({ loggedIn: true, uname: result.uname, uid: result.uid });
        return true;
      }
    } catch (_) {}
    return false;
  }

  onMount(() => {
    // 显式订阅路由 store → 本地变量（比 $currentRoute 更可靠）
    unsubRoute = currentRoute.subscribe((v) => {
      route = v;
    });

    listen("bot-event", (event) => {
      const data = event.payload;
      if (!data) return;
      switch (data.type) {
        case "log":
          appendLog({ time: data.time, level: data.level, msg: data.msg });
          break;
        case "stats":
          isRunning.set(data.running);
          botStats.set({
            total_replied: data.total_replied,
            start_time: data.start_time,
            last_check: data.last_check,
            consecutive_failures: data.consecutive_failures,
          });
          break;
        case "status":
          isRunning.set(data.running);
          break;
        case "video_list":
          videos.set(data.videos || []);
          break;
        case "alert":
          // 需要用户处理的问题（登录失效 / 连续失败）——用横幅而不是一闪而过的 toast，
          // 否则 Cookie 过期后机器人会静默失败一整晚都没人发现
          alertInfo = {
            level: data.level || "warning",
            title: data.title || "需要注意",
            message: data.message || "",
          };
          showToast(data.level === "error" ? "error" : "info", data.title || "需要注意");
          break;
      }
    }).then((fn) => { unlistenFn = fn; });

    listen("update-status", (event) => {
      if (event.payload) updateStatus.set(event.payload);
    }).then((fn) => { unlistenUpdateFn = fn; });

    getUpdateStatus()
      .then((status) => { if (status) updateStatus.set(status); })
      .catch(() => {});

    // 后台加载配置：先判断协议是否已同意；同意后才做登录校验与向导判定
    (async () => {
      let cfg = null;
      try {
        cfg = await getConfig();
      } catch (_) {}

      if (!isAgreementAccepted(cfg)) {
        agreementAccepted = false;
        return;
      }
      agreementAccepted = true;
      if (cfg?.auth?.enabled && cfg?.auth?.password) {
        locked = true;
      }
      await bootAfterAgreement(cfg);
    })();
  });

  onDestroy(() => {
    if (unsubRoute) unsubRoute();
    if (unlistenFn) unlistenFn();
    if (unlistenUpdateFn) unlistenUpdateFn();
  });

  /// 用户同意协议后的完整启动流程（登录校验、向导判定、状态同步）
  async function bootAfterAgreement(cfg) {
    const hasLogin = isLoggedIn(cfg);
    const hasAi = isAiConfigured(cfg);
    // 配置里没有登录信息，但 Cookie 可能只存在于 bilibili_cookie.json
    const needsLiveCheck = hasAi && !hasLogin;
    const liveLogin = needsLiveCheck ? await hasLiveLogin() : false;

    // 已完成过向导，或登录 + AI 都已配置齐全 → 不再打扰
    wizardDone = !needsSetupWizard(cfg, liveLogin);

    // 启动时同步机器人运行状态（事件未到达前避免显示陈旧的"已停止"）
    try {
      const st = await getBotStatus();
      if (st) {
        isRunning.set(!!st.running);
        botStats.set({
          total_replied: st.total_replied ?? 0,
          start_time: st.start_time ?? null,
          last_check: st.last_check ?? null,
          consecutive_failures: st.consecutive_failures ?? 0,
        });
      }
    } catch (_) {}

    // 需要兜底校验时上面已调用过 verifyCookie，避免重复请求
    if (!needsLiveCheck) {
      try {
        const result = await verifyCookie();
        if (result?.valid) {
          loginStatus.set({ loggedIn: true, uname: result.uname, uid: result.uid });
        }
      } catch (_) {}
    }
  }

  async function handleAgreementAccepted() {
    agreementAccepted = true;
    let cfg = null;
    try {
      cfg = await getConfig();
    } catch (_) {}
    if (cfg?.auth?.enabled && cfg?.auth?.password) {
      locked = true;
    }
    await bootAfterAgreement(cfg);
  }

  function handleWizardDone() {
    wizardDone = true;
    // wizardDone 变化后 need tick，然后导航
    setTimeout(() => {
      navigate("/");
    }, 0);
  }

  async function handleUnlock() {
    unlocking = true;
    try {
      const ok = await verifyPassword(pwdInput);
      if (ok) {
        locked = false;
        pwdInput = "";
      } else {
        showToast("error", "密码错误");
      }
    } catch (e) {
      showToast("error", "验证失败: " + e);
    }
    unlocking = false;
  }
</script>

{#if agreementAccepted === null}
  <div class="app-layout">
    <div class="full-content">
      <div class="boot-loading">加载中...</div>
    </div>
  </div>
{:else if !agreementAccepted}
  <AgreementGate on:accepted={handleAgreementAccepted} />
{:else if locked}
  <div class="lock-screen">
    <form class="lock-card" on:submit|preventDefault={handleUnlock}>
      <div class="lock-icon">🔒</div>
      <h1>访问密码</h1>
      <p class="lock-hint">请输入密码以继续</p>
      <input
        type="password"
        bind:value={pwdInput}
        placeholder="密码"
        autocomplete="current-password"
        disabled={unlocking}
      />
      <button type="submit" disabled={unlocking || !pwdInput}>
        {unlocking ? "验证中..." : "解锁"}
      </button>
    </form>
  </div>
{:else if wizardDone === null}
  <div class="app-layout">
    <div class="full-content">
      <div class="boot-loading">加载中...</div>
    </div>
  </div>
{:else if !wizardDone}
  <div class="app-layout">
    <div class="full-content">
      <Wizard on:done={handleWizardDone} />
    </div>
  </div>
{:else}
  <div class="app-layout">
    <Sidebar />
    <div class="main-content">
      <UpdateBanner />
      {#if alertInfo}
        <div class="alert-banner" class:error={alertInfo.level === "error"} role="alert">
          <span class="alert-badge">{alertInfo.level === "error" ? "错误" : "警告"}</span>
          <div class="alert-body">
            <strong>{alertInfo.title}</strong>
            {#if alertInfo.message}<span>{alertInfo.message}</span>{/if}
          </div>
          <button class="alert-close" on:click={() => (alertInfo = null)} aria-label="关闭提醒">×</button>
        </div>
      {/if}
      <svelte:component this={
        route === "/login"    ? Login :
        route === "/config"   ? Config :
        route === "/logs"     ? Logs :
        route === "/history"  ? History :
        route === "/settings" ? Settings :
        Dashboard
      } />
    </div>
  </div>
{/if}

<!-- 通知层提到条件分支之外：锁屏、向导、主界面共用同一个 Toast -->
<Toast />

<style>
  :global(*) { margin: 0; padding: 0; box-sizing: border-box; }
  :global(body) {
    font-family: "Microsoft YaHei", "PingFang SC", sans-serif;
    background: #1a1a2e;
    color: #e0e8f0;
    overflow: hidden;
  }
  .app-layout { display: flex; height: 100vh; }
  .full-content {
    flex: 1; display: flex; align-items: center; justify-content: center;
    background: #1a1a2e;
  }
  .main-content {
    flex: 1; overflow-y: auto; padding: 24px 28px; background: #1a1a2e;
  }
  .boot-loading { font-size: 0.9rem; color: #8aa0b8; letter-spacing: 1px; }

  /* 需要用户处理的提醒（登录失效 / 连续失败），常驻到用户手动关闭 */
  .alert-banner {
    display: flex; align-items: flex-start; gap: 10px;
    padding: 10px 14px; margin-bottom: 16px;
    border: 1px solid #8a6d1f; border-radius: 10px;
    background: #2a2413; color: #f0d68a;
    font-size: 0.85rem; line-height: 1.5;
  }
  .alert-banner.error { border-color: #7a2b2b; background: #2b1616; color: #f0a0a0; }
  .alert-badge {
    flex-shrink: 0; padding: 1px 7px; border-radius: 4px;
    border: 1px solid currentColor; font-size: 0.72rem; line-height: 1.6;
  }
  .alert-body { flex: 1; display: flex; flex-direction: column; gap: 2px; }
  .alert-body strong { font-size: 0.88rem; }
  .alert-body span { opacity: 0.9; }
  .alert-close {
    flex-shrink: 0; background: none; border: none; cursor: pointer;
    color: inherit; opacity: 0.7; font-size: 1.1rem; line-height: 1; padding: 0 2px;
  }
  .alert-close:hover { opacity: 1; }
  :global(::-webkit-scrollbar) { width: 6px; }
  :global(::-webkit-scrollbar-track) { background: #0f1a2e; }
  :global(::-webkit-scrollbar-thumb) { background: #334; border-radius: 3px; }

  .lock-screen {
    display: flex; align-items: center; justify-content: center;
    height: 100vh; background: #1a1a2e;
  }
  .lock-card {
    display: flex; flex-direction: column; align-items: center; gap: 12px;
    background: #16213e; border: 1px solid #1e3a5f; border-radius: 14px;
    padding: 36px 40px; width: 320px;
  }
  .lock-icon { font-size: 2.4rem; }
  .lock-card h1 { font-size: 1.2rem; color: #00b4d8; }
  .lock-hint { font-size: 0.82rem; color: #8aa0b8; margin-top: -6px; }
  .lock-card input {
    width: 100%; padding: 10px 12px; border-radius: 8px;
    border: 1px solid #1e3a5f; background: #0d1b2a; color: #e0e8f0;
    font-size: 0.9rem; outline: none;
  }
  .lock-card input:focus { border-color: #00b4d8; }
  .lock-card button {
    width: 100%; padding: 10px; border: none; border-radius: 8px;
    background: #00b4d8; color: #fff; font-size: 0.9rem; font-weight: 600;
    cursor: pointer;
  }
  .lock-card button:hover { opacity: 0.9; }
  .lock-card button:disabled { opacity: 0.5; cursor: not-allowed; }
</style>
