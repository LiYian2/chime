# Chime 桌面资源实测

用一台 Mac 在同一天分别测试四种常驻状态。这里衡量的是 Chime 主进程的稳定运行开销。实际占用会随桌面环境、打开的窗口、角色、待办数量和盯盘规模变化。

## 怎样测

- 2026 年 12 月 27 日，macOS 15.8.3，Apple M3，8 核，16 GiB 内存，原生 arm64 发布构建。主面板收起，每个场景重开进程，用全新的临时工作区。关闭同步、手机网关、推送、剪贴板和微简报。
- 每轮按下方顺序启动四次，各预热 8 秒、连续采样 60 秒。每秒读一次计数器，含首尾共 61 个样本。内存先取每轮中位数，CPU 与唤醒次数用首尾差。每组做三轮，每列再取三轮中位数。CSV 的 `max` 列只是采样时看到的最大值，可能错过启动和切换角色时的瞬时峰值。
- `tray` 只留托盘。`static` 显示内置静态桌宠。`animated` 循环播放本机的一张 1536 × 1872 透明 WebP，使用[待机动作](PETS.md)。角色图片不在仓库中。
- `full` 在动画上加一档公开行情和 Verre。当天休市，通过 `price.refresh` 每 10 秒请求一次 `510300`，含预热共 7 次。每轮结束检查行情源返回了有效快照。查询使用真实的桌面行情路径，休市结果不会触发提醒。盘中测试会由交易时段调度器负责刷新。
- 只采样 Chime 主进程，排除 curl、CLI、Verre 服务和测量工具本身。两类唤醒各自统计，不相加。这些数字不能换算成整机功耗，也不代表盘中持续成交、大量股票或频繁 Agent 事件的负载。

## 官方 Verre 空白实例

[预览版构建 7c42c65](https://github.com/LiYian2/chime/commit/7c42c65a26a4ce79ad366bdefa9e8ebfb48fcb85)连接官方 Verre 0.8.7 空白实例。[逐轮数据](measurements/macos-m3-verre.csv)包含 12 次独立测量。临时服务没有 Agent 适配器，启动时核对空白摘要，Chime 通过新建的临时授权接入。在采样前后都检查桌面进程和该端口间的连接。日常 Verre 的授权和会话没有参与测试。

| 模式 | 单核 CPU % | RSS MiB | 物理内存占用 MiB | 中断唤醒 / 60 秒 | 封装空闲唤醒 / 60 秒 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 纯托盘 | 0.0103 | 53.156 | 12.971 | 11 | 0 |
| 静态桌宠 | 0.0070 | 60.156 | 16.908 | 8 | 0 |
| 动态桌宠 | 0.0939 | 85.453 | 33.283 | 62 | 1 |
| 动态桌宠、行情、官方 Verre | 0.0946 | 69.797 | 35.971 | 65 | 1 |

这三轮里，动画待机比静态桌宠多约 16 MiB 物理内存，每分钟多约 54 次中断唤醒。想减少常驻开销时，可以在设置里切回静态图，或隐藏桌宠只留托盘。

## 模拟会话事件

[本轮构建 36bb778](https://github.com/LiYian2/chime/commit/36bb778273cb305b3f63870ea2276c6424cff7cf)使用同样的行情请求，Verre 一侧由本机测试服务模拟 0.8.7。它发送一次正常完成，随后提供一个运行和一个待回答的会话摘要，覆盖 WebSocket 事件与定时核对。[逐轮数据](measurements/macos-m3.csv)包含 12 次独立测量。

| 模式 | 单核 CPU % | RSS MiB | 物理内存占用 MiB | 中断唤醒 / 60 秒 | 封装空闲唤醒 / 60 秒 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 纯托盘 | 0.0137 | 60.531 | 10.955 | 9 | 0 |
| 静态桌宠 | 0.0120 | 52.781 | 12.846 | 9 | 0 |
| 动态桌宠 | 0.1301 | 83.406 | 29.674 | 63 | 1 |
| 动态桌宠、行情、模拟 Verre | 0.1475 | 85.688 | 30.346 | 66 | 1 |

两组数据来自不同时间、不同构建，不能用组间差值估算单个会话或某次提交的开销。

## 怎么理解数字

[采样脚本](../scripts/measure_process.py)通过 macOS 的 `proc_pid_rusage` 读取 [RUSAGE_INFO_V2](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/resource.h) 和 [XNU 进程计数器](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/kern/bsd_kern.c#L1195)。CPU 是用户态与内核态用时之和占实测时长的比例，一个逻辑核心满载为 100%。RSS 可计入共享映射，会随系统内存压力变动。比较模式时同时看 `ri_phys_footprint`，短时 RSS 低并不意味着增加功能能节省内存。两列唤醒分别取自 `ri_interrupt_wkups` 和 `ri_pkg_idle_wkups`。

Linux 可以单独运行采样脚本读取 [proc_pid_stat](https://man7.org/linux/man-pages/man5/proc_pid_stat.5.html) 的 CPU 和 RSS。脚本与目标进程需由同一个启动器直接启动、属于同一用户。该接口缺少对应的物理内存和唤醒指标，脚本输出 `null`。

## 在 macOS 复测

在可显示桌面窗口的用户会话中，从 Chime 源码根目录运行。需要 Rust、Python 3 和一个自己有权使用的[本机角色包](PETS.md)。先编译应用与测试程序，后者负责在隔离目录用相同解码器校验所选精灵表。使用 `--live-quotes` 才会加入第四项并向行情服务请求该代码。

```sh
bash scripts/build-release.sh
bash scripts/package-macos.sh target/release/chime-desktop target/release/Chime.app
cargo test --locked -p chime-desktop --bin chime-desktop --no-run
sheet="/path/to/spritesheet.webp"
python3 -B scripts/benchmark_desktop.py \
  --binary target/release/Chime.app/Contents/MacOS/chime-desktop \
  --sheet "$sheet" --warmup 8 --seconds 60 --live-quotes
```

缺省使用模拟 Verre 事件。要运行[官方空白服务](VERRE.md#用官方空白服务验证连接)，另加 `--verre /path/to/verre/target/debug/verre`，指定自己从官方源码构建、不含 Agent 适配器的 CLI。不要传入个人会话、启动链接或配置目录。

[测量程序](../scripts/benchmark_desktop.py)每个场景向标准输出写一行 JSON。重复三次保留各轮结果。屏幕上会短暂出现托盘或桌宠，请让它自然待机。应用意外退出、解码失败或行情无效时应丢弃该轮。
