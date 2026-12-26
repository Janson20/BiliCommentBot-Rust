<script>
  import { USER_AGREEMENT, PRIVACY_POLICY } from "../lib/legal.js";

  export let initialTab = "terms";

  let tab = initialTab === "privacy" ? "privacy" : "terms";
  $: doc = tab === "privacy" ? PRIVACY_POLICY : USER_AGREEMENT;
</script>

<div class="legal-document">
  <div class="legal-head">
    <div class="legal-tabs" role="tablist" aria-label="协议文档">
      <button
        type="button"
        role="tab"
        class:active={tab === "terms"}
        aria-selected={tab === "terms"}
        on:click={() => (tab = "terms")}
      >
        用户协议
      </button>
      <button
        type="button"
        role="tab"
        class:active={tab === "privacy"}
        aria-selected={tab === "privacy"}
        on:click={() => (tab = "privacy")}
      >
        隐私政策
      </button>
    </div>
    <span class="legal-meta">版本 v{doc.version} · 更新于 {doc.updatedAt}</span>
  </div>

  <div class="legal-body" aria-label={doc.title}>
    <h3>{doc.title}</h3>
    <p class="preamble">{doc.preamble}</p>
    {#each doc.sections as section}
      <h4>{section.heading}</h4>
      {#each section.paragraphs || [] as p}
        <p>{p}</p>
      {/each}
      {#if section.bullets?.length}
        <ul>
          {#each section.bullets as item}
            <li>{item}</li>
          {/each}
        </ul>
      {/if}
    {/each}
  </div>
</div>

<style>
  .legal-document {
    display: flex;
    flex-direction: column;
    min-height: 0;
    height: 100%;
    background: #0d1b2a;
    border: 1px solid #1e3a5f;
    border-radius: 10px;
    overflow: hidden;
  }
  .legal-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 14px;
    background: #16213e;
    border-bottom: 1px solid #1e3a5f;
    flex-shrink: 0;
  }
  .legal-tabs {
    display: flex;
    gap: 6px;
  }
  .legal-tabs button {
    padding: 6px 14px;
    border: 1px solid #1e3a5f;
    border-radius: 6px;
    background: transparent;
    color: #8aa0b8;
    font-size: 0.84rem;
    cursor: pointer;
  }
  .legal-tabs button:hover {
    color: #e0e8f0;
    border-color: #2a4a6f;
  }
  .legal-tabs button.active {
    background: #00b4d8;
    border-color: #00b4d8;
    color: #fff;
    font-weight: 600;
  }
  .legal-meta {
    font-size: 0.74rem;
    color: #5a7a9a;
    white-space: nowrap;
  }
  .legal-body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 18px 22px 22px;
    color: #c3d2e0;
    font-size: 0.83rem;
    line-height: 1.85;
    outline: none;
  }
  .legal-body h3 {
    font-size: 1.05rem;
    color: #00b4d8;
    margin-bottom: 10px;
    text-align: center;
  }
  .legal-body h4 {
    font-size: 0.88rem;
    color: #e0e8f0;
    margin: 16px 0 6px;
  }
  .legal-body p {
    margin-bottom: 8px;
    word-break: break-word;
  }
  .legal-body .preamble {
    padding: 10px 12px;
    border-left: 3px solid #00b4d8;
    background: #13243a;
    border-radius: 4px;
    color: #b0c4de;
  }
  .legal-body ul {
    margin: 4px 0 10px;
    padding-left: 20px;
  }
  .legal-body li {
    margin-bottom: 6px;
    word-break: break-word;
  }
</style>
