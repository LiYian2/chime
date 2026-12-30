# 在桌宠里看 Codex 状态

在 macOS 或 Ubuntu 打开「设置 → Codex · 本机状态 → 接收 Codex 状态」。打开「待办 → Codex → 会话详情」查看各个会话。需要处理的排在前面，编号在这次启动期间有效，时间为最近一次观察到状态变化的本地时间。点桌宠上的提示可以回到这里。请在原来的 Codex 窗口里批准或回答。

## 两个来源

| 来源 | 可以看到 | 限制 |
| --- | --- | --- |
| [共享 app-server](https://developers.openai.com/codex/app-server/#thread-status-changes) | 运行、待批准、待回答、失败、空闲 | 只接收该服务连接后发来的状态变化。断开连接时活跃会话变为未知 |
| [本机命令 Hooks](https://developers.openai.com/codex/hooks/) | 发送新请求、调用工具、出现审批请求、停止或中断等事件 | 需要在对应的 Codex 环境审核。审批是否仍在等待、用户是否已答复，单靠这些事件无法确定 |

两处使用同一个订阅账户时，桌面、终端和 Verre 依然可能各用一个服务。Chime 按同一 Codex 会话合并来自上述两个来源的状态。同一轮已有共享服务确认的活动状态时，以服务的标记为准。收到 `waitingOnApproval` 或 `waitingOnUserInput` 分别显示「待批准」或「待回答」，两种标记可以同时出现。只收到 `PermissionRequest` 时显示「审批请求」。连续 5 分钟没收到后续 Hook 的推断状态会变为未知，1 小时后隐藏。空闲不计为完成。「等待 Hooks」表示本次启动尚未收到事件，无法据此判断用户有没有审核。

[Verre](VERRE.md) 有自己的根会话和完成统计。它与 Codex 独立显示。经 Verre 启动的任务若也触发了本机 Hooks，两个来源都可能显示，不能直接相加。

## 配置 Hooks

1. 确认 `"$HOME/.local/bin/chime-desktop" --version` 能运行。若路径不同，用实际安装的可执行文件替换[示例](../examples/codex-hooks.json)中的命令。自定义工作区需要在 `--codex-hook` 前加 `--data-dir` 和工作区目录的绝对路径。路径含空格时请保留引号。
2. 把示例中的七种事件合并进当前用户的 `$CODEX_HOME/hooks.json`，默认是 `~/.codex/hooks.json`。已有文件请先备份，在各事件数组中追加，保留已有 Hooks 和 `config.toml` 中的通知配置。一个事件只加一次。
3. 按 [Codex 审核说明](https://developers.openai.com/codex/hooks/#review-and-trust-hooks) 在 `/hooks` 或桌面端的 Hooks 设置中逐项确认命令和路径，信任你认可的命令。修改配置后需重新核对。不同的 Codex 配置目录各自生效。
4. 新开一轮简短任务，检查 Chime 是否显示「已收到 Hooks」。已有会话不会回放。某个客户端未发送事件时，这个客户端的状态可能缺失。

在 Codex CLI 0.180.0 中，输入 `/hooks` 后按方向键选事件，按回车看详情。检查来源是自己的 `~/.codex/hooks.json`，命令只运行安装好的 Chime 并以 `--codex-hook` 结尾。审核未信任项时，按当前界面的提示确认。若已显示 `Trust Trusted` 且勾选了 `[x]`，这项已经启用，此时空格或回车会切换开关。按 Esc 返回。七项是 `UserPromptSubmit`、`PermissionRequest`、`PreToolUse`、`PostToolUse`、`Stop`、`Interrupt` 和 `SessionEnd`。也可从 Codex 桌面端「设置 → Hooks」审核。无需重启已在接收的 Chime。

Chime 只尝试当前用户的 `$CODEX_HOME/app-server-control/app-server-control.sock`。使用其他本地 Unix 套接字的开发者可以在启动 Chime 前设置 `CHIME_CODEX_SOCKET`。只发送初始化握手，处理 `thread/status/changed`。不会列出历史会话、读取转录、订阅具体对话、代答或发起审批。

## 本机隐私与停用

- 官方 Hook 的标准输入可能包含原始提示词、命令及工具结果。Chime 跳过这些字段，只提取事件名和会话、轮次标识。发送给桌宠的是 19 字节的本机数据报，其中标识已缩短为摘要。输入过大、无效、超时或接收端不在时静默丢弃。命令不会输出审批决定。
- 共享服务可能附带其他协议消息，接收器忽略无关消息。事件只保存在内存，不写工作区、审计、日志或双机同步。系统通知仅含状态计数。
- 接收开关保存在本机数据目录的 `codex.enabled`。演示模式和无界面盯盘服务都不会启用接收。「停止接收」关闭连接，清掉内存状态。要让 Codex 停止调用辅助命令，在 Codex 中禁用相应项目，或仅移除自己加入的七项。
