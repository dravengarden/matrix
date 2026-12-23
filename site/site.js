const root = document.documentElement;
const header = document.querySelector(".site-header");
const themeColor = document.querySelector('meta[name="theme-color"]');
const navToggle = document.querySelector(".nav-toggle");
const navigation = document.querySelector(".site-navigation");
const preferencesControl = document.querySelector(".preferences-control");
const preferencesToggle = document.querySelector(".preferences-toggle");
const preferencesPopover = document.querySelector(".preferences-popover");
const backToTop = document.querySelector(".back-to-top");
const themeChoices = [...document.querySelectorAll("[data-theme-choice]")];
const languageChoices = [...document.querySelectorAll("[data-language-choice]")];
const colorSchemeQuery = globalThis.matchMedia("(prefers-color-scheme: dark)");

let themeMode = ["system", "light", "dark"].includes(root.dataset.themeMode)
  ? root.dataset.themeMode
  : "system";

function resolvedTheme(mode) {
  if (mode === "system") return colorSchemeQuery.matches ? "dark" : "light";
  return mode;
}

function setThemeMode(mode, { persist = true } = {}) {
  if (!["system", "light", "dark"].includes(mode)) return;
  themeMode = mode;
  const theme = resolvedTheme(mode);
  const canvas = theme === "dark" ? "rgb(13, 17, 16)" : "rgb(243, 246, 244)";
  root.dataset.theme = theme;
  document.querySelectorAll("source[data-theme-art-dark]").forEach((source) => {
    source.setAttribute("media", theme === "dark" ? "all" : "not all");
  });
  root.dataset.themeMode = mode;
  root.style.backgroundColor = canvas;
  document.body?.style.setProperty("background-color", canvas);
  themeColor?.setAttribute("content", canvas);
  themeChoices.forEach((choice) => {
    choice.setAttribute("aria-pressed", String(choice.getAttribute("data-theme-choice") === mode));
  });
  if (!persist) return;
  try {
    localStorage.setItem("matrix-site-theme", mode);
  } catch (_) {
    // A theme choice can remain session-local when storage is unavailable.
  }
}

setThemeMode(themeMode, { persist: false });

themeChoices.forEach((choice) => {
  choice.addEventListener("click", () => {
    setThemeMode(choice.getAttribute("data-theme-choice") ?? "system");
  });
});

colorSchemeQuery.addEventListener?.("change", () => {
  if (themeMode === "system") setThemeMode("system", { persist: false });
});

const zhMessages = {
  "appearance.title": "为全天专注而生，默认舒适的 Matrix 主题。",
  "appearance.description":
    "默认提供深邃柔和的 Matrix Dark 与清透舒眼的 Matrix Light 主题；也可在设置中随时切换至 Lilac Garden 或 13 套经典 IDE 社区主题。",
  "appearance.imageAlt":
    "Matrix Dark、Matrix Light、Lilac Garden、Everforest、Tokyo Night 与 Catppuccin 主题预览",
  "meta.title": "Matrix — 远程 Agent IDE",
  "meta.description":
    "Matrix 是自托管远程 Agent IDE，可从一个控制平面安全调度你的多台机器上的 Codex、Claude Code、Antigravity、Grok 与 DeepSeek runtime。",
  "meta.socialDescription":
    "在一个自托管控制平面中管理你的 Agent 与 Machine，由独立版本、签名并固定的插件驱动。",
  "meta.twitterDescription": "自托管一个安全控制平面，调度你的多台 Machine 上的所有编码 Agent。",
  "skip.content": "跳到正文",
  "brand.home": "Matrix 首页",
  "brand.github": "在 GitHub 上查看 Matrix",
  "nav.primary": "主导航",
  "nav.product": "产品",
  "nav.safety": "安全",
  "nav.plugins": "插件",
  "nav.architecture": "架构",
  "nav.start": "开始使用",
  "nav.docs": "文档",
  "controls.site": "网站控制",
  "preferences.title": "偏好设置",
  "preferences.subtitle": "主题与语言",
  "preferences.appearance": "外观",
  "preferences.system": "跟随系统",
  "preferences.light": "浅色",
  "preferences.dark": "深色",
  "preferences.language": "语言",
  "fleet.aria":
    "实时拓扑：Desktop 与 Mobile 通过一个 Matrix Hub 连接三台 Machine 和六个 Agent；每台 Machine 同时运行两个 Agent",
  "fleet.live": "实时拓扑",
  "fleet.clients": "客户端",
  "fleet.machines": "Machines",
  "fleet.agents": "Agents",
  "fleet.controlPlane": "Matrix Hub",
  "fleet.yourPlugin": "你的插件",
  "hero.eyebrow": "自托管远程 Agent IDE",
  "hero.agents": "你的 Agent。",
  "hero.machines": "你的机器。",
  "hero.workspace": "一个工作区。",
  "hero.hosted": "由你托管。",
  "hero.lede":
    "在你的基础设施上自托管 Matrix，调度每台已加入 Machine 上的 Codex、Claude Code、Antigravity、Grok 与 DeepSeek；稍后重新连接时，worker 仍持续运行在原 Machine 上。",
  "hero.ownership": "你的控制平面。你的数据。你的凭据。永远属于你。",
  "hero.run": "运行 Matrix",
  "hero.explore": "探索插件",
  "hero.signals": "Matrix 平台特性",
  "hero.signal.acp": "ACP 原生",
  "hero.signal.plugins": "已签名 + 已固定插件",
  "hero.signal.safety": "故障关闭安全",
  "hero.signal.platforms": "Linux + macOS Machines",
  "hero.imageAlt":
    "Matrix Desktop 与 Phone 通过一个 Hub 连接多台 macOS 和 Linux Machine 的抽象界面",
  "facts.aria": "Matrix 远程控制与安全数据",
  "facts.controlPlane": "自托管实例",
  "facts.fanout": "Machine 扇出",
  "facts.providers": "Agent 提供方",
  "facts.verification": "发布校验",
  "safety.eyebrow": "安全内建",
  "safety.title.remote": "远程控制。",
  "safety.title.local": "本地边界。",
  "safety.signed": "签名并固定",
  "safety.signedBody": "发布者、契约、插件包与 runtime 工件共同解析为同一个不可变发布。",
  "safety.scoped": "以 Machine 为边界",
  "safety.scopedBody": "在一台 Machine 上安装 Provider，不会静默更改其他 Machine。",
  "safety.closed": "故障关闭",
  "safety.closedBody": "不兼容或被篡改的字节永远不会替换当前启用的 generation。",
  "product.eyebrow": "一个控制平面，两种专用界面",
  "product.title.near": "工作运行在哪里，",
  "product.title.where": "你都在现场。",
  "product.intro":
    "即使浏览器关闭，Matrix 仍让 Machine 上的 worker 持续运行。之后可从桌面或手机重新连接到同一 Session、状态与 worktree。",
  "desktop.label": "01 / Desktop",
  "desktop.title": "键盘优先，一切可见。",
  "desktop.body":
    "密集的 Session 导航、分屏工作区、Vim motion、可见命令和实时工具输出，让 Desktop 成为真正的 IDE，而不是拉伸后的移动布局。",
  "desktop.keyboardAria": "在 Matrix Desktop 的每个界面中使用类 Vim 键盘控制",
  "desktop.keyboard": "键盘控制一切",
  "desktop.keyboardDetail": "类 Vim · 所有界面均可寻址",
  "desktop.imageAlt": "正在编写 Markdown Prompt 的三栏 Matrix Desktop 抽象界面",
  "mobile.label": "02 / Mobile",
  "mobile.title": "触控优先，同一份运行中的工作。",
  "mobile.body":
    "聚焦的 Agent 视图、原生选择与粘贴、大尺寸触控目标、安全的键盘行为，以及渐进展开的代码工具。",
  "mobile.imageAlt": "Matrix Mobile 的 Sessions、Agent 对话与代码智能抽象界面",
  "capabilities.aria": "Matrix 核心能力",
  "capabilities.machines": "Machines",
  "capabilities.machinesBody": "把工作放到合适的主机",
  "capabilities.agent": "Agent",
  "capabilities.agentBody": "计划、工具、Prompt、权限",
  "capabilities.code": "代码",
  "capabilities.codeBody": "Diff、符号、诊断、Git",
  "capabilities.sessions": "Sessions",
  "capabilities.sessionsBody": "暂停、恢复、重连、排序",
  "ecosystem.eyebrow": "插件生态",
  "execution.eyebrow": "本地与远端执行",
  "execution.title.ai": "AI 在一台 Machine 上。",
  "execution.title.work": "工作在另一台上。",
  "execution.choose": "先选择项目，再选择 AI",
  "execution.chooseBody":
    "按 Machine 和目录浏览项目，再选择已安装的 AI。Matrix 根据 AI 和项目所在的机器自动判断 Local 或 Remote。",
  "execution.provider": "每个 Provider 一个 Plugin",
  "execution.providerBody":
    "Codex 和 Claude Code 各自通过现有 Plugin 支持两种模式。Remote 模式下，AI runtime 和认证留在一台 Machine；文件、命令和任务进程由项目所在的 Machine 执行。",
  "execution.target": "始终使用同一个绑定目标",
  "execution.targetBody":
    "Agent 工具、Code、Review、Git 和上传使用同一台项目 Machine。Matrix 负责路由、重连和取消。目标不可用时，不会静默切换到运行 AI 的机器执行。",
  "ecosystem.title.main": "插件不是附加项。",
  "ecosystem.title.emphasis": "它们就是产品边界。",
  "ecosystem.intro":
    "每个集成都通过同一套通用生命周期独立版本化、打包、签名、发布、安装、升级、回滚与移除。Matrix 从类型化契约中读取能力，而不是硬编码供应商界面。",
  "plugins.filterAria": "筛选插件",
  "plugins.filter.all": "全部",
  "plugins.filter.agent": "Agent 提供方",
  "plugins.filter.code": "代码智能",
  "plugins.filter.authentication": "身份认证",
  "plugins.filter.telemetry": "遥测",
  "plugins.filter.evals": "评估指标包",
  "plugins.filter.translator": "文档翻译",
  "plugins.filter.extension": "工作区扩展",
  "plugins.filter.review": "评审扩展",
  "plugins.filter.memory": "记忆",
  "plugins.filter.calls": "Agent 调用",
  "plugins.filter.browser": "Machine 浏览器",
  "plugins.filter.mcp": "MCP 服务",
  "plugins.browse": "查看源码",
  "plugins.kind.agent": "Agent 提供方",
  "plugins.kind.code": "代码智能",
  "plugins.kind.authentication": "身份认证",
  "plugins.kind.telemetry": "遥测",
  "plugins.kind.evals": "评估指标包",
  "plugins.kind.translator": "文档翻译",
  "plugins.kind.extension": "工作区扩展",
  "plugins.kind.review": "评审扩展",
  "plugins.kind.memory": "记忆",
  "plugins.kind.calls": "Agent 调用",
  "plugins.kind.browser": "Machine 浏览器",
  "plugins.kind.mcp": "MCP 服务",
  "plugins.summary.github":
    "使用工作区所在 Machine 已有的 GitHub CLI 登录态，查看仓库的拉取请求、Issues 和 Actions。",
  "plugins.summary.vasco": "声明式 Vasco 变更规范识别、摘要校验与审批指引扩展。",
  "plugins.summary.fleet":
    "通过独立运行的 Fleet MCP 服务查询节点、队列与服务状态，执行受权操作并检索回执。",
  "plugins.summary.evals-cache": "Matrix Evals Controller 指标注册表中的五项声明式缓存指标。",
  "plugins.summary.evals-mcp": "Matrix Evals Controller 指标注册表中的五项声明式 MCP 指标。",
  "plugins.summary.evals-tools": "Matrix Evals Controller 指标注册表中的五项声明式工具指标。",
  "plugins.summary.targum": "边读边译：按 Markdown 结构流式翻译文档，并只重译改动的部分。",
  "plugins.component": "组件",
  "plugins.summary.codex": "采用标准 OpenAI 账户与配置的 Codex",
  "plugins.summary.claude-code": "采用标准 Anthropic 账户与配置的 Claude Code",
  "plugins.summary.grok": "使用标准 xAI 认证的官方 Grok Build Agent",
  "plugins.summary.antigravity":
    "使用个人 Google 账号的官方 Antigravity CLI（Google 不支持在 Matrix 中使用）",
  "plugins.summary.codex-deepseek": "运行于隔离 DeepSeek runtime、支持 V4 Flash 与 V4 Pro 的 Codex",
  "plugins.summary.claude-deepseek":
    "运行于隔离 DeepSeek runtime、提供百万 token 通道的 Claude Code",
  "plugins.summary.deepseek-harness": "运行于隔离 DeepSeek runtime 的 DeepSeek 官方 Agent Harness",
  "plugins.summary.matrix-pi-deepseek":
    "基于官方 Pi 并为 Matrix 定制的 DeepSeek 编码 Agent，提示词前缀保持字节稳定",
  "plugins.summary.matrix-pi-anthropic":
    "使用 Anthropic API 密钥的 Matrix Pi 编码 Agent，项目工具仅在远程执行机器上运行。",
  "plugins.summary.matrix-pi-openai":
    "基于官方 Pi 并为 Matrix 定制、使用 OpenAI API 额度的编码 Agent，提示词前缀保持字节稳定",
  "plugins.summary.matrix-pi-gemini":
    "基于官方 Pi 并为 Matrix 定制、使用 Google AI Ultra 计划的编码 Agent，一次登录各机器通用，提示词前缀保持字节稳定",
  "plugins.summary.zed": "为每个已连接 worktree 提供进程隔离的符号、悬停、定义与引用。",
  "plugins.summary.machine-browser":
    "运行在 Machine 上、由所有者操作的 Chromium，用于账户登录，每个账户相互隔离。",
  "plugins.summary.zion": "在所有 Agent 会话之间共享、有证据支撑的长期记忆。",
  "plugins.summary.review":
    "通过 Matrix 托管调用，由另一类 Agent 进行只读的代码审查、设计审查和分析。",
  "plugins.summary.better-auth":
    "通过严格 OIDC 接入自托管 Better Auth（v1.7+）：private_key_jwt Ed25519、EdDSA JWKS、max_age=0、RFC 9207 iss 与 Back-Channel Logout。",
  "plugins.summary.passkey":
    "由硬件支持的 Passkeys，支持主登录与高敏操作二次验证，凭据存储归插件所有。",
  "plugins.summary.password":
    "可选的本地密码登录，复用 Controller 内置密码驱动，无额外数据表或浏览器代码。",
  "plugins.summary.google": "通过已签名的 OIDC 端点与服务端私有凭据使用 Google 账号登录。",
  "plugins.summary.apple": "通过 ES256 客户端断言与 form_post 回调使用 Apple Services ID 登录。",
  "auth.title": "模块化登录。已签名插件，私有凭据。",
  "auth.intro":
    "身份认证沿用与其他能力相同的已签名纯数据插件契约。插件包只声明协议元数据并选择由 Matrix 封闭托管的登录渲染器，不包含任何浏览器代码。",
  "auth.betterAuth":
    "自托管 OIDC（v1.7+），支持 private_key_jwt Ed25519、EdDSA JWKS、max_age=0、RFC 9207 iss 与 Back-Channel Logout",
  "auth.local": "可选本地密码登录与 WebAuthn Passkeys，支持主登录及高敏操作二次验证",
  "auth.social": "面向 Google、Apple 或任意符合规范的 OIDC 身份提供方的标准插件包",
  "auth.config":
    "客户端凭据、上游 subject 映射与登录顺序均保留在 Controller 受保护的私有 MATRIX_AUTH_CONFIG 中。精确的版本与摘要固定确保发布新包不会静默替换正在使用的登录方式。",
  "auth.guide": "身份认证插件总览 →",
  "auth.betterAuthGuide": "Better Auth OIDC 配置指南 →",
  "telemetry.title": "默认本地记录，三种信号，一个可选插件。",
  "telemetry.default":
    "诊断日志、指标和链路默认保存在私有的本地 SQLite 分段中，并提供本地 Clio 诊断。这些诊断记录不是会话或用量账本数据库。",
  "telemetry.logs": "诊断事件与错误日志",
  "telemetry.metrics": "计数器与延迟直方图",
  "telemetry.traces": "采样的客户端 → Controller → Machine → worker 链路",
  "telemetry.enable":
    "如需启用可选导出，在兼容的 Machine 上安装已签名的遥测后端插件，在 Controller 中选择确切版本和摘要，再在 Machine 私有的 telemetry.json 中配置各信号的目的地。仅安装不会发送数据。插件使用标准 OTLP/HTTP protobuf，不会安装外部服务，也不需要 OpenTelemetry Collector。",
  "telemetry.safety":
    "开启导出后仍保留本地记录。每种信号可独立关闭，远端故障不会阻塞会话。不自动导出原始 Prompt 或 Agent 输出，也不回放此前的本地文件。",
  "telemetry.guide": "安装、精确配置与送达验证 →",
  "lifecycle.eyebrow": "已签名、已固定、故障关闭",
  "lifecycle.title": "统一生命周期，没有移动目标。",
  "lifecycle.intro":
    "构建、Catalog 接入与目标 Machine 校验同一个不可变发布。不兼容的字节会故障关闭，当前 generation 继续运行。",
  "lifecycle.aria": "Matrix 插件生命周期",
  "lifecycle.build": "构建",
  "lifecycle.buildBefore": "类型化 manifest 与 payload 组成一个纯数据",
  "lifecycle.period": "。",
  "lifecycle.sign": "签名",
  "lifecycle.signBody": "发布者身份、契约指纹与每个 runtime 工件被绑定在一起。",
  "lifecycle.publish": "发布",
  "lifecycle.publishBody": "Catalog 暴露不可变发布，而不会静默安装。",
  "lifecycle.install": "安装",
  "lifecycle.installBody": "选定的 Machine 以原子方式启用完整 generation。",
  "lifecycle.run": "运行",
  "lifecycle.runBody": "在明确变更前，Session 始终固定到确切的已安装发布。",
  "manifest.aria": "Matrix 插件 manifest 示例",
  "contract.typed": "类型化能力",
  "contract.typedTitle": "让插件描述自己。",
  "contract.typedBody":
    "Provider 标识、设置、认证、模型控制、活动、Transcript 风格与主机行为全部通过已验证的数据契约传递。",
  "contract.shared": "共享组件",
  "contract.sharedTitle": "复用实现，保持独立发布。",
  "contract.sharedBody":
    "插件固定到精确的 SDK、UI、runtime 与代码智能组件。组件可以独立演进，而不会把整个生态变成一个单体。",
  "contract.isolation": "Machine 隔离",
  "contract.isolationTitle": "安装到工作真正运行的地方。",
  "contract.isolationBody":
    "Hub 把 Catalog 发布与每台 Machine 的平台和契约连接起来。凭据与 runtime 状态留在各自的所有权边界。",
  "topology.eyebrow": "一个远程控制平面",
  "topology.title.one": "一个地方调度",
  "topology.title.every": "所有 Machine。",
  "topology.intro":
    "Desktop 与 Mobile 汇入同一个自托管 Matrix Hub。Hub 在已加入的 Machines 之间路由持久 Session，让你无需切换 IDE 或 SSH tab 即可切换主机，并重连同一个不会被移动或停止的 worker。",
  "topology.read": "阅读架构",
  "topology.aria":
    "Desktop 与 Mobile 通过一个自托管 Matrix Hub 连接三台 macOS 和 Linux Machine 的系统拓扑",
  "topology.keyboard": "键盘",
  "topology.touch": "触控",
  "topology.controlPlane": "一个控制平面",
  "topology.connected": "已连接",
  "topology.yourPlugins": "Grok · 你的插件",
  "start.eyebrow": "开源，随时可构建",
  "start.title": "让每个 Agent 触手可及。",
  "start.intro":
    "在固定版本的 Nix shell 中从源码构建，在你的 HTTPS 域名后用 SQLite 或 PostgreSQL 运行一个 Hub，再加入实际工作所在的 Linux 与 macOS Machines。",
  "start.github": "在 GitHub 查看",
  "start.plugin": "构建插件",
  "start.quick": "matrix — 快速开始",
  "start.copy": "复制",
  "footer.tagline": "为持续流动的工作而生的远程 Agent IDE。",
  "footer.product": "产品",
  "footer.desktop": "Desktop + Mobile",
  "footer.ecosystem": "插件生态",
  "footer.architecture": "架构",
  "footer.developers": "开发者",
  "footer.source": "源码",
  "footer.docs": "文档",
  "footer.contract": "平台契约",
  "footer.top": "返回顶部",
  "footer.license": "MIT 许可 · 基于 ACP 构建",
  "footer.contributing": "参与贡献",
  "footer.issues": "问题反馈",
  "start.step.build": "构建并启动 Hub",
  "start.step.buildBody": "固定版本的 Nix 工具链，默认使用 SQLite。",
  "start.step.proxy": "通过 HTTPS 提供服务",
  "start.step.proxyBody": "同主机 TLS 反向代理与设备注册 →",
  "start.step.enroll": "加入你的 Machines",
  "start.step.enrollBody": "一次性注册码，Machine 主动外连 →",
};

const originalText = new WeakMap();
const originalAttributes = new WeakMap();

function translatedValue(key, language) {
  if (language !== "zh") return null;
  const value = zhMessages[key];
  return typeof value === "function" ? value() : (value ?? null);
}

function applyTranslations(language) {
  document.querySelectorAll("[data-i18n]").forEach((node) => {
    if (!originalText.has(node)) {
      originalText.set(node, node.textContent.trim());
    }
    const translated = translatedValue(node.dataset.i18n, language);
    node.textContent = translated ?? originalText.get(node);
  });

  for (const attribute of ["aria-label", "alt", "content"]) {
    document.querySelectorAll(`[data-i18n-${attribute}]`).forEach((node) => {
      let originals = originalAttributes.get(node);
      if (!originals) {
        originals = {};
        originalAttributes.set(node, originals);
      }
      if (!(attribute in originals)) {
        originals[attribute] = node.getAttribute(attribute) ?? "";
      }
      const key = node.getAttribute(`data-i18n-${attribute}`);
      node.setAttribute(attribute, translatedValue(key, language) ?? originals[attribute]);
    });
  }
}

const runtimeMessages = {
  en: {
    openNavigation: "Open navigation",
    closeNavigation: "Close navigation",
    openPreferences: "Open preferences",
    closePreferences: "Close preferences",
    pluginsShown: (count) => `${String(count)} plugins shown`,
    copy: "Copy",
    copied: "Copied",
  },
  zh: {
    openNavigation: "打开导航",
    closeNavigation: "关闭导航",
    openPreferences: "打开偏好设置",
    closePreferences: "关闭偏好设置",
    pluginsShown: (count) => `显示 ${String(count)} 个插件`,
    copy: "复制",
    copied: "已复制",
  },
};

let language = root.dataset.language === "zh" ? "zh" : "en";

function refreshControlLabels() {
  const messages = runtimeMessages[language];
  const navigationOpen = navToggle?.getAttribute("aria-expanded") === "true";
  const preferencesOpen = preferencesToggle?.getAttribute("aria-expanded") === "true";
  navToggle?.setAttribute(
    "aria-label",
    navigationOpen ? messages.closeNavigation : messages.openNavigation,
  );
  preferencesToggle?.setAttribute(
    "aria-label",
    preferencesOpen ? messages.closePreferences : messages.openPreferences,
  );
}

function setLanguage(nextLanguage, { persist = true } = {}) {
  language = nextLanguage === "zh" ? "zh" : "en";
  root.dataset.language = language;
  root.lang = language === "zh" ? "zh-CN" : "en";
  applyTranslations(language);
  languageChoices.forEach((choice) => {
    choice.setAttribute(
      "aria-pressed",
      String(choice.getAttribute("data-language-choice") === language),
    );
  });
  refreshControlLabels();
  const filterStatus = document.querySelector("#plugin-filter-status");
  const visibleCount = Number(filterStatus?.dataset.visibleCount);
  if (filterStatus && Number.isFinite(visibleCount)) {
    filterStatus.textContent = runtimeMessages[language].pluginsShown(visibleCount);
  }
  if (!persist) return;
  try {
    localStorage.setItem("matrix-site-language", language);
  } catch (_) {
    // A language choice can remain session-local when storage is unavailable.
  }
}

setLanguage(language, { persist: false });

languageChoices.forEach((choice) => {
  choice.addEventListener("click", () => {
    setLanguage(choice.getAttribute("data-language-choice") ?? "en");
  });
});

function closeNavigation() {
  navToggle?.setAttribute("aria-expanded", "false");
  navigation?.classList.remove("is-open");
  refreshControlLabels();
  updateBackToTop();
}

function closePreferences({ restoreFocus = false } = {}) {
  preferencesToggle?.setAttribute("aria-expanded", "false");
  preferencesPopover?.setAttribute("hidden", "");
  refreshControlLabels();
  updateBackToTop();
  if (restoreFocus) preferencesToggle?.focus();
}

navToggle?.addEventListener("click", () => {
  const opening = navToggle.getAttribute("aria-expanded") !== "true";
  if (opening) closePreferences();
  navToggle.setAttribute("aria-expanded", String(opening));
  navigation?.classList.toggle("is-open", opening);
  refreshControlLabels();
  updateBackToTop();
});

preferencesToggle?.addEventListener("click", () => {
  const opening = preferencesToggle.getAttribute("aria-expanded") !== "true";
  if (opening) closeNavigation();
  preferencesToggle.setAttribute("aria-expanded", String(opening));
  preferencesPopover?.toggleAttribute("hidden", !opening);
  refreshControlLabels();
  updateBackToTop();
});

navigation?.querySelectorAll("a").forEach((link) => {
  link.addEventListener("click", closeNavigation);
});

document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape") return;
  const preferencesOpen = preferencesToggle?.getAttribute("aria-expanded") === "true";
  closeNavigation();
  closePreferences({ restoreFocus: preferencesOpen });
});

document.addEventListener("click", (event) => {
  const target = event.target;
  if (!(target instanceof Node)) return;
  if (!navigation?.contains(target) && !navToggle?.contains(target)) {
    closeNavigation();
  }
  if (!preferencesControl?.contains(target)) closePreferences();
});

function updateHeader() {
  header?.classList.toggle("is-scrolled", globalThis.scrollY > 8);
}

function updateBackToTop() {
  if (!backToTop) return;
  const controlsOpen =
    navToggle?.getAttribute("aria-expanded") === "true" ||
    preferencesToggle?.getAttribute("aria-expanded") === "true";
  const threshold = Math.max(520, globalThis.innerHeight * 0.65);
  const visible = globalThis.scrollY > threshold && !controlsOpen;
  backToTop.classList.toggle("is-visible", visible);
  backToTop.setAttribute("aria-hidden", String(!visible));
  backToTop.tabIndex = visible ? 0 : -1;
}

function updateViewportChrome() {
  updateHeader();
  updateBackToTop();
}

updateViewportChrome();
globalThis.addEventListener("scroll", updateViewportChrome, { passive: true });
globalThis.addEventListener("resize", updateBackToTop, { passive: true });

backToTop?.addEventListener("click", (event) => {
  event.preventDefault();
  const reducedMotion =
    globalThis.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
  globalThis.scrollTo({
    top: 0,
    left: 0,
    behavior: reducedMotion ? "auto" : "smooth",
  });
});

const filterButtons = [...document.querySelectorAll("[data-filter]")];
const pluginCards = [...document.querySelectorAll(".plugin-card")];
const filterStatus = document.querySelector("#plugin-filter-status");

filterButtons.forEach((button) => {
  button.addEventListener("click", () => {
    const filter = button.getAttribute("data-filter") ?? "all";
    let visible = 0;

    filterButtons.forEach((candidate) => {
      candidate.setAttribute("aria-pressed", String(candidate === button));
    });
    pluginCards.forEach((card) => {
      const show = filter === "all" || card.getAttribute("data-kind") === filter;
      card.toggleAttribute("hidden", !show);
      if (show) visible += 1;
    });
    if (filterStatus) {
      filterStatus.dataset.visibleCount = String(visible);
      filterStatus.textContent = runtimeMessages[language].pluginsShown(visible);
    }
  });
});

const copyButton = document.querySelector("[data-copy-target]");

async function copyQuickStart() {
  const targetId = copyButton?.getAttribute("data-copy-target");
  const source = targetId ? document.getElementById(targetId) : null;
  // Copy only runnable commands: prompts, comments, and sample output are
  // presentation and must not reach the shell.
  const clone = source?.cloneNode(true);
  clone?.querySelectorAll("[data-copy-exclude]").forEach((node) => node.remove());
  const text = (clone?.textContent ?? "")
    .split("\n")
    .filter((line) => line.trim() !== "")
    .join("\n");
  if (!text) return;

  try {
    await navigator.clipboard.writeText(text);
  } catch (_) {
    const textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.style.position = "fixed";
    textarea.style.opacity = "0";
    document.body.append(textarea);
    textarea.select();
    document.execCommand("copy");
    textarea.remove();
  }

  if (copyButton) {
    copyButton.textContent = runtimeMessages[language].copied;
    globalThis.setTimeout(() => {
      copyButton.textContent = runtimeMessages[language].copy;
    }, 1600);
  }
}

copyButton?.addEventListener("click", () => void copyQuickStart());

document.querySelectorAll("[data-current-year]").forEach((node) => {
  node.textContent = String(new Date().getFullYear());
});

const revealItems = [...document.querySelectorAll(".reveal")];
const reducedMotion = globalThis.matchMedia?.("(prefers-reduced-motion: reduce)").matches;

if (!("IntersectionObserver" in globalThis) || reducedMotion) {
  revealItems.forEach((item) => item.classList.add("is-visible"));
} else {
  const observer = new IntersectionObserver(
    (entries) => {
      entries.forEach((entry) => {
        if (!entry.isIntersecting) return;
        entry.target.classList.add("is-visible");
        observer.unobserve(entry.target);
      });
    },
    { rootMargin: "0px 0px -7%", threshold: 0.08 },
  );
  revealItems.forEach((item) => observer.observe(item));
}
