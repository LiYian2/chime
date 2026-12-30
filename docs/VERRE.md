# Verre 本机状态

Chime 支持 Verre 0.8.7、0.8.8 和 0.8.10 的协议版本 1。默认关闭，演示模式不连接。两台电脑分别授权，只显示各自的本机状态。单独从终端或 Codex 桌面端启动的任务请看 [Codex 本机状态](CODEX.md)。

## 连接与退出

1. 确认本机 Verre 正在运行。打开 Chime 的「设置 → Verre · 本机状态 → 连接 Verre」。
2. 在密码框粘贴自己信任的 [Verre 本机启动链接](https://github.com/EveningStudy/verre/blob/v0.8.10/docs/API.md#L5-L25)。例如 `verre serve` 启动时打印的链接含 `/#token=`。也可粘贴已获授权的本机会话值，后者仅用于默认端口 47600。只有桌面窗口时请看下文。远程配对码不能用于本机接口。
3. 选择「只读连接」。默认只在本次运行使用。macOS 和 Linux 可选「记住授权」，下次启动时重连。不要向其他人发送启动链接或会话值，也不要贴入 CLI、日志或问题报告。
4. 「断开并忘记」会停止连接，清空本机计数并删除 Chime 保存的授权。它不会替你修改 Verre 的服务端设置或吊销其他会话。

### 只装了 Verre 桌面版

在 0.8.10 中，[桌面端](https://github.com/EveningStudy/verre/blob/v0.8.10/apps/desktop/src-tauri/src/core.rs#L51-L64)自己启动本地服务并取得启动链接，界面没有找到另行导出的按钮。「远程访问」中的配对链接供其他设备使用，[本机请求会被拒绝](https://github.com/EveningStudy/verre/blob/v0.8.10/crates/verre-core/src/server/auth.rs#L926-L946)。只有在 Chime 中查看 Verre 的本机会话状态时才需要此授权，单独使用 Codex Hooks 可跳过。

若平时用桌面版，可在空闲时用[同版官方 CLI](https://github.com/EveningStudy/verre/releases/tag/v0.8.10)完成一次本机连接。先确认当前用户、Verre 数据目录和端口与桌面版一致。默认目录为 `~/.verre`。同一[数据目录同时只能由一个实例占用](https://github.com/EveningStudy/verre/blob/v0.8.10/crates/verre-core/src/home.rs#L960-L967)。

1. 等 Verre 中的任务结束，再完全退出 Verre。在 Mac 上可按 ⌘Q。Chime 保持运行。
2. 暂停剪贴板历史，在私有终端运行 `verre serve --port 47600`，按实际 CLI 路径与本机端口调整。[终端打印的本机链接](https://github.com/EveningStudy/verre/blob/v0.8.10/crates/verre-cli/src/main.rs#L75-L103)可授予完整本机权限。只粘贴到 Chime，勿分享、截图或交给脚本记录。
3. 依照上面的步骤连接。勾选「记住授权」才会在下次启动 Chime 时自动恢复，请根据下文的本机存储方式决定。
4. Chime 显示「已连接」后，在该终端按 Control+C 停掉临时服务，清除复制的链接，重新打开原来的 Verre。Chime 会重试连接。使用同目录同端口时，[已签发的本机会话会保留](https://github.com/EveningStudy/verre/blob/v0.8.10/crates/verre-core/src/home.rs#L493-L510)。若端口已变更或授权失效，重新取得对应的本机链接再连接。

## 计数怎么读

待办页顶部显示「运行 1 · 新完成 1 · 待回答 1」。展开「详情」可看到「待处理　Codex #2」等根会话，优先列出需要处理的会话。编号在本次连接中保持稳定。点「已阅」仅清零 Chime 本机的完成数，不会改变 Verre 中的未读状态。

在 [0.8.10 的适配器](https://github.com/EveningStudy/verre/blob/v0.8.10/crates/verre-agent-codex/src/session.rs#L1000-L1009) 中，审批和提问都可能表现为等待输入。Chime 只显示可验证的状态。若等待输入且没有明确的问题标记，就显示「待处理」。若有非阻塞问题且仍在运行，详情会标出「待回答 · 运行中」，汇总只算一次。可对照 [Verre 侧栏的状态判断](https://github.com/EveningStudy/verre/blob/v0.8.10/apps/web/src/state/threadState.ts#L18-L37)。

- [`threads.active`](https://github.com/EveningStudy/verre/blob/v0.8.7/docs/API.md#L50-L52) 给出当前活跃的根会话。过滤归档、内部会话及子会话，按根会话去重。每个根会话只归入一个状态。
- 「失败」优先级最高，要求状态为 `error` 且仍有未查阅的失败标记。其余会话中，`openQuestion` 为真时显示「待回答」。[非阻塞问题](https://github.com/EveningStudy/verre/blob/v0.8.7/docs/API.md#L141)可能从等待输入一直保留到回合结束，状态转为空闲时不会重复提醒。其余等待输入的会话显示「待处理」，仍在运行的会话计入「运行」。详见 [0.8.7 的活动筛选](https://github.com/EveningStudy/verre/blob/v0.8.7/crates/verre-core/src/service.rs#L1954-L1971) 和 [0.8.8 的对应实现](https://github.com/EveningStudy/verre/blob/v0.8.8/crates/verre-core/src/service.rs#L1954-L1971)。
- [会话摘要](https://github.com/EveningStudy/verre/blob/v0.8.7/apps/web/src/api/bindings/ThreadSummary.ts) 无法区分所有审批与提问。[具体请求类型](https://github.com/EveningStudy/verre/blob/v0.8.7/apps/web/src/api/bindings/RequestBody.ts) 属于更详细的会话数据，Chime 不加载它。请在 Verre 中确认和处理。
- 「新完成」只累加实际收到的 [`thread.completed`](https://github.com/EveningStudy/verre/blob/v0.8.7/docs/API.md#L113-L126) 正常结束事件。同一根会话的两轮完成计两次。进入空闲、从列表消失、重连和重新同步都不会增加计数。断线时明确标明状态未知，保留已收到的未阅完成数，不补算缺失的轮次。
- 首次连接和重连的第一份摘要静默建立基准。之后会话进入待处理、待回答或失败时，桌宠标签显示数量。开启静默系统通知且系统允许时还会发一条汇总。运行和完成只更新计数。

## 授权与隐私边界

**Verre 的本机会话权限较广。** 只读是 Chime 在客户端的限制。连接前只访问 `127.0.0.1` 上的 `/api/health`，验证版本后在同一 TCP 连接上继续。只接受 http 的本机回环启动链接，端口取自链接，不扫描端口、不走代理、不跟随重定向。不读取 Verre 的配置文件、浏览器凭据或日志。健康检查只能核对协议，不能验证本机进程身份，请只在可信设备使用。

启动链接的令牌经 [`POST /api/auth/local`](https://github.com/EveningStudy/verre/blob/v0.8.7/crates/verre-core/src/server/auth.rs#L752-L767) 换成本机会话。Verre 端会[保存会话的散列值，至多保留 64 个](https://github.com/EveningStudy/verre/blob/v0.8.7/crates/verre-core/src/home.rs#L491-L501)。重连复用换得的会话。Chime 仅在用户勾选记住授权且收到有效摘要后，将端口与会话写入本机数据目录的 `verre.session`。这是权限为 `0600` 的明文文件，要求文件归当前用户所有、无其他硬链接、没有符号链接，且目录不允许其他用户写入。启动令牌不会写入文件。不要把整个本机数据目录放进共享盘。

WebSocket 只发送 [`app.hello`](https://github.com/EveningStudy/verre/blob/v0.8.7/apps/web/src/api/protocol.ts#L99-L117) 和 `threads.active`。**Verre 会在摘要和列表事件中附带标题、预览等字段，目前没有只发状态的选项。** 这些字节会随协议帧抵达进程，解码时跳过这些字段，只取统计所需的状态和根会话元数据。会话标识仅在内存中用于去重和比较，不展示、不写入通知。不会打开对话、加载条目、回答问题或批准操作。授权和状态不进入工作区、同步、CLI、审计或手机端。桌面构建关闭底层 WebSocket 的调试和跟踪日志，防止原始帧被记录。

连接和请求均在后台执行。会话变化会触发合并刷新，空闲时每 45 秒核对一次。网络中断从 2 秒起退避重试，上限 60 秒。授权被拒、版本不兼容时停止自动尝试。若 Verre 改用了新端口，请断开后使用新的启动链接。

## 隔离验收与资源测量

`cargo test --workspace --locked verre` 使用本机随机端口和合成事件，不访问真实服务。手动测量时，在一个终端创建空的临时数据目录，运行一次性模拟服务。

```sh
dir="$(mktemp -d)"
printf '%s\n' "$dir"
CHIME_VERRE_FIXTURE="$dir" cargo test -p chime-desktop --bin chime-desktop local_verre_benchmark -- --ignored --nocapture
```

看到 `Local Verre fixture ready` 后，从另一终端启动桌面程序并用 `--data-dir` 指向上方打印的临时目录。不要带 `--demo`。模拟端只接受一次连接，使用虚构授权，随后显示一项运行、一项待回答和一次新完成。正常关闭 Chime 后模拟端会退出。这个流程能验证桌面端的协议处理与界面，无法代表真实 Verre 的会话分布与负载。

## 用官方空白服务验证连接

macOS 上还可用 [Verre v0.8.10](https://github.com/EveningStudy/verre/releases/tag/v0.8.10) 的官方 CLI 做一次独立验证，或从可信的官方源码使用 `cargo build --locked --no-default-features -p verre-cli` 构建无 Agent 适配器版本。在 Chime 源码目录运行下列测试，将示例路径替换为 CLI 的绝对路径。

```sh
CHIME_VERRE_TEST_BIN=/path/to/verre/target/debug/verre \
  cargo test --locked -p chime-desktop --bin chime-desktop upstream_verre_empty -- --ignored
```

测试清空子进程环境，指定临时 `HOME`、`VERRE_HOME` 和动态回环端口。它在进程内用启动链接授权，确认可读取空白活动摘要。停止该测试服务后，使用同一目录和端口启动第二个实例，检查原 Chime 接收器能否自行恢复。重连不读取第二个启动链接，断线不计为新完成。日常使用的 Verre 无需退出。事件计数另由上面的受控数据验证。
