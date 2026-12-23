/**
 * Every sentence of the public website, in English and Chinese. The pages in
 * `directions/` only hold structure, so the wording can change here alone.
 * Values are trusted HTML. Each claim must be true in the current main branch.
 */
const en = {
  lang: "en",
  title: "Matrix: your own agent factory",
  description:
    "Run a team of coding agents on your own machines, and steer it from desktop or phone. Self-hosted, open source.",

  "nav.how": "How it works",
  "nav.start": "Get started",
  "nav.docs": "Docs",
  "nav.docsUrl": "https://github.com/dravengarden/matrix#documentation",
  "nav.label": "Main",
  "nav.other": "中文",
  "nav.otherLang": "zh-CN",
  skip: "Skip to content",

  headline: "Your own agent factory.",
  lead: "Run a team of coding agents on your own machines, and steer it from desktop or phone.",
  "cta.start": "Get started",
  "cta.source": "Read the source",
  notice: "Open source, MIT. Before 1.0: you build it from source, and interfaces still change.",
  example: "Example project with invented data.",
  /** Between two items, and between two sentences. */
  comma: ", ",
  space: " ",

  "alt.desktop":
    "Matrix on the desktop. Left, sessions of several agents on three machines. Right, Claude Code reports that Codex reviewed its fix, and asks for permission to push the branch.",
  "alt.approval":
    "Matrix on a phone. Claude Code asks for permission to push a branch, with the buttons Allow once, Always allow and Deny.",
  "alt.sessions":
    "Matrix on a phone. A list of sessions in two folders, each with its agent and machine.",
  "alt.review":
    "The result of a review by Codex: needs attention, one finding of high severity, with file and line.",
  "alt.diff": "The changed file in the code view, with removed and added lines.",

  "plan.caption": "One small factory: three machines, seven sessions, one person.",
  "plan.desk": "Control desk",
  "plan.deskWho": "You, on desktop or phone",
  "plan.deskAsk": "Waiting for you",
  "plan.deskPush": "Claude Code wants to push a branch",
  "plan.deskQueue": "Queued next",
  "plan.deskNote": "Write the release note",
  "plan.auto": "Automations",
  "plan.autoWhen": "Weekdays, 07:00",
  "plan.autoWhat": "Look for broken links",
  "plan.working": "working",
  "plan.ready": "ready",
  "plan.waiting": "waiting for you",
  "plan.winter": "Winter timetable",
  "plan.winterCall": "asked Codex for a review: 1 finding",
  "plan.search": "Harbour search",
  "plan.tests": "Clock change tests",
  "plan.testsFrom": "handed over by Winter timetable",
  "plan.map": "Route map on phones",
  "plan.prices": "Import ticket prices",
  "plan.vendors": "one of the vendors you can mix",
  "plan.links": "Broken links",
  "plan.contrast": "Text contrast",

  "machines.title": "Your machines are the floor",
  "machines.body":
    "Work runs on Linux and macOS computers you already own. Each one connects out to your Matrix server, so it needs no open port. In a Git project, every session gets a worktree of its own.",
  "agents.title": "Agents of different vendors do the work",
  "agents.body":
    "Pick the agent for the job, not one product for everything. Each is a signed plugin that you install on the machines that should run it.",
  "agents.review": "can review for others",
  "agents.antigravity": "Google does not support this use",
  "agents.deepseek": "DeepSeek Harness, or Codex and Claude Code on DeepSeek models",
  "agents.pi": "Our own agent, for models of OpenAI, Anthropic, Google and DeepSeek",
  "agents.own": "Your own",
  "agents.ownBody": "Any agent that speaks ACP, packed as a plugin",
  "calls.title": "They call, review and delegate",
  "calls.body":
    "An agent can ask an agent of another vendor for a second opinion. The reviewer gets a fixed, read-only copy of the change and returns findings with file and line. Longer work goes to a session of its own, and the first agent hears when it is done.",
  "auto.title": "Automations start work",
  "auto.body":
    "Run Codex on a schedule or by hand. An automation is a small file. You approve each version in the browser before it may run, and automations stay off until you switch them on.",
  "desk.title": "Queues and approvals are the control desk",
  "desk.body":
    "Follow plans, tool calls and diffs as they happen. Queue the next task while one is running. When an agent needs permission, answer from the desk or from your phone. Desktop is built for the keyboard, the phone for touch.",
  "keep.title": "Work goes on without you",
  "keep.body":
    "Each session runs in its own process on its machine, apart from the browser and the server.",
  "keep.client": "You close the browser",
  "keep.clientThen": "The agent keeps working. Any device picks the session up where it is.",
  "keep.server": "The server restarts",
  "keep.serverThen": "Running agents stay up. Their output is replayed when it is back.",
  "keep.network": "A machine loses its connection",
  "keep.networkThen": "It reconnects by itself and sends what the server missed.",

  "build.title": "How it is built",
  "build.body":
    'One server, written in Rust, keeps the order of events, the queue and the permissions, and stores them in SQLite. A small host program on each machine starts the agents. They speak the open <a href="https://agentclientprotocol.com/">Agent Client Protocol</a>.',
  "build.actors":
    "State that must survive is moving into actors. An actor takes one message at a time, and its new state is written to disk together with everything it wants to happen next. Automations already run this way. Sessions are being moved.",
  "build.link": "How sessions stay alive",

  "start.title": "Get started",
  "start.body": "You need Nix with flakes, Git, and Linux or macOS. Build the server and start it:",
  "start.next":
    "Put an HTTPS proxy on the same computer in front of <code>127.0.0.1:3333</code> and open your address. Enter the setup code from the server log to create your account. Then add a machine in Settings.",
  "start.agents":
    "One step is still rough: there is no public download of the agent plugins yet. You build and sign the ones you want, then install them on a machine.",
  "start.link": "Full steps in the README",

  "status.title": "What it is not, yet",
  "status.body":
    "You do not put a requirement in and get a finished product out. You decide what starts, what is allowed and what is merged. Matrix has one user per server today, and no stable release.",
  "status.next":
    "Next: sessions on the actor system, and a supervisor that acts for a session. Today the supervisor only watches the sessions you choose and tells you when one has to wait.",

  "plugins.title": "Everything that plugs in",
  "plugins.body": "The plugins in this repository, read from their manifests.",
  "kind.agent_provider": "Agents",
  "kind.code_intelligence": "Code intelligence",
  "kind.call_profile": "Reviews",
  "kind.memory_backend": "Memory",
  "kind.workspace_extension": "Workspace",
  "kind.review_extension": "Review tools",
  "kind.machine_browser": "Browser",
  "kind.mcp_server": "MCP servers",
  "kind.authentication_provider": "Sign-in",
  "kind.telemetry_backend": "Telemetry",
  "kind.eval_metric_pack": "Metrics",

  "footer.license": "MIT License",
  "footer.issues": "Issues",
  "footer.privacy": "This page loads nothing from other sites and runs no scripts.",

  "shift.title": "One morning in the factory",
  "shift.body":
    "A made-up ferry company, three computers in one house, and what happens before lunch.",
  "shift.t1": "An automation starts",
  "shift.p1":
    "Codex reads the ferry site and looks for broken links. The schedule was approved once, in the browser. It finds four and leaves a report.",
  "shift.t2": "You describe a bug",
  "shift.p2":
    "Winter departures show up an hour late. Claude Code takes it on the computer called workshop, in a worktree of its own. It hands the clock tests to a second session, where Codex writes them on the Mac called studio.",
  "shift.t3": "Codex checks the fix",
  "shift.p3":
    "Claude Code asks for a second opinion. Codex reads a fixed copy of the change and finds one real mistake: on the night the clocks go back, 02:30 happens twice.",
  "shift.t4": "You close the laptop",
  "shift.p4":
    "Nothing stops. The agents run on their machines, not in your browser. If the server restarts, they keep going too.",
  "shift.t5": "The phone asks",
  "shift.p5":
    "The fix is ready and Claude Code wants to push the branch. You read the command and allow it once.",
  "shift.t6": "You read the change",
  "shift.p6":
    "Back at the desk, you go through the diff, leave a note on a line and queue the next task.",
  "parts.title": "What makes it a factory",
};

export type Copy = typeof en;

const zh: Copy = {
  lang: "zh-CN",
  title: "Matrix：你自己的 agent 工厂",
  description: "一支编码 agent 团队，跑在你自己的机器上，电脑和手机都能指挥。自托管，开源。",

  "nav.how": "怎么运作",
  "nav.start": "上手",
  "nav.docs": "文档",
  "nav.docsUrl": "https://github.com/dravengarden/matrix/blob/main/README.zh-CN.md#文档",
  "nav.label": "主导航",
  "nav.other": "English",
  "nav.otherLang": "en",
  skip: "跳到正文",

  headline: "你自己的 agent 工厂。",
  lead: "一支编码 agent 团队，跑在你自己的机器上，电脑和手机都能指挥。",
  "cta.start": "开始使用",
  "cta.source": "看源码",
  notice: "MIT 开源。还没到 1.0：目前要从源码构建，接口也还会变。",
  example: "示例项目，数据都是虚构的。",
  comma: "，",
  space: "",

  "alt.desktop":
    "Matrix 桌面端。左侧是三台机器上不同 agent 的会话；右侧，Claude Code 报告 Codex 已审查它的修复，并请求推送分支。",
  "alt.approval":
    "手机上的 Matrix。Claude Code 请求推送分支，下面是允许一次、始终允许和拒绝三个按钮。",
  "alt.sessions": "手机上的 Matrix。两个文件夹里的会话列表，每条标明 agent 和机器。",
  "alt.review": "Codex 的审查结果：需要处理，一条高严重度问题，附文件和行号。",
  "alt.diff": "代码视图里的改动文件，能看到删除和新增的行。",

  "plan.caption": "一座小工厂：三台机器，七个会话，一个人。",
  "plan.desk": "控制台",
  "plan.deskWho": "你，在电脑或手机前",
  "plan.deskAsk": "等你决定",
  "plan.deskPush": "Claude Code 想推送一个分支",
  "plan.deskQueue": "排在后面",
  "plan.deskNote": "写发布说明",
  "plan.auto": "自动化",
  "plan.autoWhen": "工作日 07:00",
  "plan.autoWhat": "检查失效链接",
  "plan.working": "进行中",
  "plan.ready": "就绪",
  "plan.waiting": "等你决定",
  "plan.winter": "冬季时刻表",
  "plan.winterCall": "请 Codex 审查：发现 1 个问题",
  "plan.search": "港口搜索",
  "plan.tests": "时钟切换测试",
  "plan.testsFrom": "由“冬季时刻表”交办",
  "plan.map": "手机上的航线图",
  "plan.prices": "导入票价",
  "plan.vendors": "不同厂商可以混着用",
  "plan.links": "失效链接",
  "plan.contrast": "文字对比度",

  "machines.title": "你的机器就是厂房",
  "machines.body":
    "活儿跑在你手头的 Linux 和 macOS 电脑上。每台机器主动连到你的 Matrix 服务器，不用对外开端口。在 Git 项目里，每个会话都有自己的 worktree。",
  "agents.title": "干活的是不同厂商的 agent",
  "agents.body":
    "什么活儿用什么 agent，不必只押一家。每个 agent 都是签过名的插件，装在需要它的机器上就行。",
  "agents.review": "可以替别人审查",
  "agents.antigravity": "Google 官方不支持这种用法",
  "agents.deepseek": "DeepSeek Harness，或用 DeepSeek 模型的 Codex 和 Claude Code",
  "agents.pi": "我们自己的 agent，可用 OpenAI、Anthropic、Google 和 DeepSeek 的模型",
  "agents.own": "你自己的",
  "agents.ownBody": "任何支持 ACP 的 agent，打包成插件即可",
  "calls.title": "它们互相请教、审查、分活",
  "calls.body":
    "一个 agent 可以找另一家的 agent 听听意见。审查方拿到的是改动的固定只读副本，返回的问题带文件和行号。更长的活儿交给单独的会话，做完会通知原来的 agent。",
  "auto.title": "自动化负责开工",
  "auto.body":
    "让 Codex 定时运行，也可以手动触发。一项自动化就是一个小文件，每个版本都要你在浏览器里批准才能跑。这个功能默认关闭，由你打开。",
  "desk.title": "队列和审批就是控制台",
  "desk.body":
    "计划、工具调用和 diff 随时看得到。一件事还在做，就能把下一件排进队列。agent 需要许可时，在电脑或手机上都能答复。桌面端为键盘设计，手机端为触屏设计。",
  "keep.title": "你走开，活儿照做",
  "keep.body": "每个会话在自己的机器上有独立的进程，和浏览器、服务器都分开。",
  "keep.client": "你关掉浏览器",
  "keep.clientThen": "agent 继续干活。换任何设备打开，都能接着看。",
  "keep.server": "服务器重启",
  "keep.serverThen": "正在运行的 agent 不会停。服务器回来后，漏掉的输出会补上。",
  "keep.network": "某台机器断网",
  "keep.networkThen": "它会自己重连，把服务器没收到的内容补发过去。",

  "build.title": "它是怎么搭起来的",
  "build.body":
    '一台用 Rust 写的服务器管着事件顺序、队列和权限，数据存在 SQLite 里。每台机器上有一个小程序负责启动 agent，双方用开放的 <a href="https://agentclientprotocol.com/">Agent Client Protocol</a> 通信。',
  "build.actors":
    "不能丢的状态正在搬进 actor。一个 actor 一次只处理一条消息，新状态和接下来要做的事一起写进磁盘。自动化已经这样运行，会话正在迁移。",
  "build.link": "会话怎么一直跑下去",

  "start.title": "上手",
  "start.body": "需要启用了 flakes 的 Nix、Git，以及 Linux 或 macOS。先构建并启动服务器：",
  "start.next":
    "在同一台电脑上放一个 HTTPS 代理，转发到 <code>127.0.0.1:3333</code>，然后打开你的地址。输入服务器日志里的设置码，创建账号。接着在设置里添加机器。",
  "start.agents":
    "有一步还比较麻烦：agent 插件目前没有公开的下载。想用哪个，就自己构建、签名，再装到机器上。",
  "start.link": "完整步骤见 README",

  "status.title": "它现在还不是什么",
  "status.body":
    "不是把需求丢进去，成品就自己出来。什么时候开工、允许做什么、合并什么，都由你决定。目前一台服务器只有一个用户，也还没有稳定版。",
  "status.next":
    "接下来：会话搬到 actor 系统上，再加一个能替会话做事的 supervisor。现在的 supervisor 只会看着你选中的会话，哪个被迫等着就告诉你。",

  "plugins.title": "所有能插上的东西",
  "plugins.body": "这个仓库里的插件，直接读自各自的清单。",
  "kind.agent_provider": "Agent",
  "kind.code_intelligence": "代码智能",
  "kind.call_profile": "审查",
  "kind.memory_backend": "记忆",
  "kind.workspace_extension": "工作区",
  "kind.review_extension": "审查工具",
  "kind.machine_browser": "浏览器",
  "kind.mcp_server": "MCP 服务",
  "kind.authentication_provider": "登录",
  "kind.telemetry_backend": "遥测",
  "kind.eval_metric_pack": "指标",

  "footer.license": "MIT 许可证",
  "footer.issues": "问题反馈",
  "footer.privacy": "本页不加载任何外部资源，也不运行脚本。",

  "shift.title": "工厂里的一个上午",
  "shift.body": "一家虚构的渡轮公司，家里三台电脑，午饭前发生的事。",
  "shift.t1": "自动化开工",
  "shift.p1":
    "Codex 读一遍渡轮网站，找失效的链接。这个定时任务只在浏览器里批准过一次。它找到四个，留下一份报告。",
  "shift.t2": "你说了一个 bug",
  "shift.p2":
    "冬季的开船时间都晚了一小时。Claude Code 在名叫 workshop 的电脑上接手，用自己的 worktree。时钟相关的测试它交给第二个会话，由 Codex 在名叫 studio 的 Mac 上写。",
  "shift.t3": "Codex 检查修复",
  "shift.p3":
    "Claude Code 想听听别人的意见。Codex 读的是改动的固定副本，找到一个真问题：时钟往回拨的那一晚，02:30 会出现两次。",
  "shift.t4": "你合上笔记本",
  "shift.p4": "什么都没停。agent 跑在各自的机器上，不在你的浏览器里。服务器重启，它们也照样干活。",
  "shift.t5": "手机来问",
  "shift.p5": "修好了，Claude Code 想推送分支。你看一眼命令，允许这一次。",
  "shift.t6": "你看改动",
  "shift.p6": "回到桌前，你过一遍 diff，在某一行留个备注，再把下一件事排进队列。",
  "parts.title": "为什么说它是工厂",
};

export const COPY = { en, zh } as const;
