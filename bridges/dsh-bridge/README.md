# dsh-agents-dock-bridge

DeepSeek Harness 的**无 UI 静默桥接插件**，供独立桌面总控工具 **Agents Dock** 实时获取 DSH 会话/子 Agent 状态并一键切回对应会话。

## 安装到本机 DSH Desktop

```powershell
# 进入本仓库根目录后执行（或替换为本机实际路径）
dsh plugin --profile desktop add ./bridges/dsh-bridge
```

安装后**重启一次 DeepSeek Harness** 生效。卸载方式：

```powershell
dsh plugin --profile desktop remove dsh-agents-dock-bridge
```

## 工作原理

- **Client 端（`lib/client.js`）**：挂载于根级 `shell.overlay` 与 `sidebar.footer.action` 且返回 `null`（不占用任何侧栏或屏幕空间），订阅 `useSessions` / `useSessionStatus`，通过同源 `fetch` 推送快照并经 `POST /agents-dock-bridge/api/poll` 长轮询接收 `openSession(id)` 指令。
- **Host 端（`lib/index.js`）**：使用 `auth: 'required'` 与 `dsh-app://` 兼容信任边界挂载同源路由，向 `~/.agents-dock/sources/dsh-live.json` 原子写入最新快照，并自动读取 `~/.agents-dock/bridge.json` 与 Agents Dock 保持本地环回长连接（任意启停顺序 1–2 秒内自动重连）。
