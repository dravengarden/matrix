<p align="right">
  <a href="README.md">English</a> · <strong>简体中文</strong>
</p>

<p align="center">
  <img src="site/assets/matrix-readme-mark.svg" width="99" height="90" alt="">
</p>

<h1 align="center">Matrix</h1>

<p align="center">
  <strong>你自己的 agent 工厂。</strong><br>
  一支编码 agent 团队，跑在你自己的机器上，电脑和手机都能指挥。
</p>

<p align="center">
  <a href="https://dravengarden.github.io/matrix/zh/">官网</a>
  · <a href="#上手">上手</a>
  · <a href="docs/INDEX.md">文档</a>
  · <a href="LICENSE">MIT 许可证</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/assets/shots/desktop-team-dark.webp">
  <img src="site/assets/shots/desktop-team-light.webp" alt="Matrix 桌面端：三台机器上不同 agent 的会话，Claude Code 正在请求推送一个经 Codex 审查过的分支">
</picture>

<p align="center"><sub>示例项目，数据都是虚构的。</sub></p>

Matrix 是一台由你自己托管的服务器。它在你的 Linux 和 macOS 电脑上启动 Codex、Claude Code
这样的编码 agent，让你在一个地方看进度、做答复、读改动。

> [!IMPORTANT]
> Matrix 还没到 1.0：目前要从源码构建，没有稳定版，接口也还会变。

## 为什么说它是工厂

- **你的机器就是厂房。** 每台机器主动连到你的服务器，不用对外开端口。在 Git 项目里，每个会话都有自己的 worktree。
- **你走开，活儿照做。** 每个会话都是所在机器上的独立进程。关掉浏览器、重启服务器，它都继续跑。
- **干活的是不同厂商的 agent。** 它们可以请对方做只读审查，也可以把任务交给一个新会话。
- **自动化负责开工。** 可以定时，也可以手动触发。每个版本都要你批准才能跑，这个功能默认关闭。
- **队列和审批就是控制台。** 排好下一件事，批准或拒绝一条命令，看 diff，在电脑或手机上都行。

不是把需求丢进去，成品就自己出来。什么时候开工、允许做什么、合并什么，都由你决定。

## 上手

需要启用了 flakes 的 [Nix](https://nixos.org/download/)、Git，以及 Linux 或 macOS。

1. 构建服务器，用 SQLite 数据库启动：

   ```sh
   git clone https://github.com/dravengarden/matrix.git
   cd matrix
   nix develop
   just install
   just build

   MATRIX_PUBLIC_ORIGIN=https://matrix.example \
     ./target/release/cowboy-controller serve \
     --database-url "sqlite://$PWD/matrix.sqlite3"
   ```

2. 在同一台电脑上放一个 HTTPS 代理，转发到 `127.0.0.1:3333`（见[传输安全](docs/device-transport-security.md)）。打开你的地址，输入服务器日志里的设置码，创建账号。

3. 添加机器。用 `just build-machine-bootstrap` 构建它需要的命令，在 Matrix 里生成一次性代码，然后在那台机器上运行（见[机器运维](docs/machine-operations.md)）：

   ```sh
   matrix register https://matrix.example --background
   ```

4. 给机器装上 agent。agent 是签过名的插件，目前没有公开的下载：想用哪个，就自己构建、签名，再发布到自己的服务器（见[插件发布](docs/plugin-packages.md#dependency-upgrade-and-release)）。

## 支持的 agent

| Agent | 模型来自 | 能替别人审查 |
| --- | --- | :---: |
| Codex | OpenAI | 是 |
| Claude Code | Anthropic | 是 |
| Antigravity¹ | Google | 是 |
| Grok Build | xAI | |
| DeepSeek Harness、Codex · DeepSeek、Claude Code · DeepSeek | DeepSeek | |
| Matrix Pi | OpenAI、Anthropic、Google、DeepSeek | |
| 你自己的 | 任何支持 [ACP](https://agentclientprotocol.com/) 的 agent，打包成插件即可 | |

<sub>¹ Google 官方不支持在 Matrix 里使用 Antigravity。</sub>

## 它是怎么运作的

一台用 Rust 写的服务器管着事件顺序、队列和权限，并存进数据库。每台机器上有一个小程序，负责准备 worktree、启动 agent。电脑和手机看到的是同一份状态，界面各做各的。

不能丢的状态正在搬进 actor：一个 actor 一次只处理一条消息，新状态和接下来要做的事一起保存。自动化已经这样运行，会话正在迁移。

完整的结构见[架构概览](docs/architecture/00-overview.md)。

## 现状

Matrix 公开开发，目前从源码使用。一台服务器只有一个用户。部署时请固定 commit，升级前先看提交历史。

## 更多

- [文档](docs/INDEX.md)和[规范](specs/README.md)
- [插件](docs/plugin-packages.md)和[登录方式](examples/authentication/README.md)
- [参与贡献](CONTRIBUTING.md)和[问题反馈](https://github.com/dravengarden/matrix/issues)
