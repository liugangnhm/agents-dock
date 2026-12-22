# Agents Dock

跨编程 Agent 的轻量桌面会话总控与一键精准跳转 HUD（Windows · Tauri v2 · Rust 原生后端 + React/TypeScript 前端）。

当你同时在 **Antigravity Desktop**、**DeepSeek Harness (`dsh`)** 等多个编程 Agent 之间并行跑任务时，Agents Dock 把所有会话的实时状态聚合到一个边缘悬浮胶囊 / 展开面板中，点一下直接唤醒目标窗口并精准切换到对应会话。

---

## 核心特性

### 1. 双态 HUD + 系统托盘 + 全局热键
- **迷你悬浮胶囊**：无边框圆角透明状态条，整个胶囊除右侧按钮外均可直接拖动至屏幕角落置顶，顶栏或胶囊主体双击快捷切换收起/展开，以脉动色点与紧凑计数展示 `待处理 / 异常 / 运行中 / 已完成`。
- **展开会话面板**：默认「活跃优先」排序（`置顶常驻 > 待处理 > 异常 > 运行中 > 已完成未读 > 空闲`），支持一键切换「全部」、按 Agent / 置顶 / Tag 标签多维筛选、关键词与标签检索、默认隐藏子任务（可在设置页随时开关显示子任务树与计数）、图钉锁定展开与跳转后自动收起。
- **自定义透明度、尺寸、流光边框与位置记忆**：支持 `30%–100%` 实时透明度调节、展开面板 8 方向边缘/边角无边框自由缩放，并配备状态感知动态流光高亮边框（独立于内容透明度保持清晰辨识，边框宽度 `0–6px` 可调）；自动持久化透明度、窗口尺寸与上次坐标（含多显示器与拔屏边界兜底），下次启动或托盘/热键呼出直接原位还原。
- **会话置顶常驻与 Tag 标签**：支持单会话一键置顶/收藏（常驻「活跃」视图且跨历史窗口保活）与多色 Tag 标签管理（快速打标、全局标签复用/清理、点击标签一键过滤），元数据独立持久化于 `~/.agents-dock/session_meta.json`。
- **系统托盘与全局快捷键**：动态绘制带状态角标的托盘图标；默认全局热键 `Alt+Shift+D`（避开常见冲突键，设置页可自定义）；单实例运行与可选开机自启。
- **克制的系统提醒**：仅当目标 App 不在前台、且会话跃迁至「待处理 / 异常 / 刚完成」时触发 Windows 系统通知（同会话同类 60 秒冷却）。

### 2. Antigravity Desktop 适配器（零侵入只读 + 原生 Win32/UIA 三级精准跳转）
- **实时状态与持久未读**：
  - Rust `rusqlite` 只读并发读 `~/.gemini/antigravity/conversation_summaries.db`（SQLite WAL）+ `notify` 监听 `.db-wal` 与 `annotations/*.pbtxt`；
  - 结合 `transcript.jsonl` 末尾识别 `ask_question` 待回答状态与父子 Agent 树；
  - 直接读取 `annotations/<id>.pbtxt` 的 `last_user_view_time` / `marked_as_unread` / 自定义标题——任务完成后只要你尚未查看，就会一直保留在「活跃」中作为「已完成未读」，你在 Antigravity 或 Dock 里查看后即时双向同步消掉。
- **原生 `IUIAutomation` COM 三级跳转**（无需鼠标坐标、不污染剪贴板）：
  1. 侧栏已挂载 `/c/<conversation_id>` 超链接精确匹配 + `ScrollIntoView` + `Invoke`；
  2. 进行中会话监控列表前缀匹配 + `Invoke`；
  3. 顶栏常驻 `Search Conversations` 弹窗 `ValuePattern.SetValue` 关键词精准命中 + 窗口标题闭环校验。

### 3. DeepSeek Harness (`dsh`) 适配器（无 UI 静默桥接插件 + 离线降级）
- 内置 [`bridges/dsh-bridge`](bridges/dsh-bridge/README.md) 静默 Cordis 插件（`return null` 零视觉占用），适配 DSH `0.3` Cordis 服务直连注入与防护读取（`sessions` / `uiWorkspace` / `uiSession` / `uiSession.sessionStatus`），通过同源路由 + 本地环回 Token 长连接实时推送四态、子 Agent 树并接收 `uiWorkspace.openSession(id)` 精准直切指令（任意启停顺序自动重连）。
- 未安装桥接插件时自动降级读取 `~/.dsh/storages/session_projcache.json` + Win32 置顶窗口，并在设置页提供一键复制安装命令。

### 4. 可扩展架构（二期预留）
- 后端抽象统一状态模型（`AgentKind` / `SessionState` / `SessionItem` / `JumpOutcome`），预留终端 CLI Agent（Claude Code、Codex、Kimi Code 等）与终端复用器聚焦器（`herdr`、`zellij`、`wezterm`）扩展位。

---

## 目录结构

```text
agents-dock/
├── src/                      # React + TypeScript 双态 HUD 前端
├── src-tauri/                # Tauri v2 Rust 原生后端
│   └── src/
│       ├── adapters/         # Antigravity (SQLite+pbtxt+UIA) & DSH 适配器
│       ├── core/             # StateHub 统一五态、跃迁通知、配置持久化
│       ├── win32/            # Win32 窗口唤醒与原生 IUIAutomation COM 封装
│       └── bridge_server.rs  # 127.0.0.1 本地环回 Token + SSE 桥接服务
└── bridges/
    └── dsh-bridge/           # DeepSeek Harness 无 UI 静默桥接插件
```

---

## 快速开始

### 方式一：直接下载 Release（Windows）
1. 前往 [Releases](https://github.com/liugangnhm/agents-dock/releases) 下载 `agents-dock.exe` 并运行（Antigravity 开箱即用）。
2. 如需解锁 DeepSeek Harness 实时四态与精准切会话，下载并解压最新版 `dsh-agents-dock-bridge-*.zip`，在终端执行：
   ```powershell
   dsh plugin --profile desktop add <解压后的 dsh-bridge 目录>
   ```
   随后**重启一次 DeepSeek Harness** 即可自动连接。

### 方式二：从源码运行与构建
前置环境：Node.js 20+、`pnpm`、Rust 工具链（MSVC）。

```powershell
git clone https://github.com/liugangnhm/agents-dock.git
cd agents-dock
pnpm install

# 开发模式运行
pnpm tauri dev

# 构建独立可执行文件（产出 src-tauri/target/release/agents-dock.exe）
pnpm tauri build --no-bundle

# 可选：安装本仓库自带的 DSH 静默桥接插件
dsh plugin --profile desktop add ./bridges/dsh-bridge
```

## 运行测试

```powershell
# DSH 静默桥接插件与环回协议测试
pnpm test:bridge

# 前端类型检查与生产构建
pnpm build

# Rust 后端单元测试与环回集成测试
cd src-tauri && cargo test
```

## License

[MIT](LICENSE)
