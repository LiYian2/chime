# Chime 跨设备同步 Schema 与架构说明

## 1. 架构分工（桌面 + 分析机 + 移动端）

```text
                    ┌──────────────────────────────┐
                    │   共享 SyncEnvelope (JSON)    │
                    │  iCloud/Syncthing/WebDAV/API │
                    └──────┬────────┬────────┬─────┘
                           │        │        │
            ┌──────────────┘        │        └──────────────┐
            ▼                       ▼                       ▼
  分析机 (Python/脚本)      桌面端 (Rust + CPUI)       移动端 (PWA + Bark/飞书)
  写入 target_price、       桌宠 + Todo + A股/ETF     只看/勾选 Todo + 接收/确认
  thesis、planned_qty       盯盘 + Shelf + Verre      目标价提醒（不需要桌宠）
```

> **为什么不为移动端强上 CPUI 或另开代码分支？**
> - `CPUI` 目前移动端仍标注为 **Experimental**（Android/iOS 仅模拟器验证），日常主力体验尚不成熟。
> - 更稳妥的方式是 **Monorepo 并列客户端 + 共享 Schema/API**（而不是维护会逐渐漂移的 git 分支）：
>   - **第一阶段**：移动端使用 **轻量 PWA 网页** + **Bark / 飞书 / Telegram 推送**，零证书、零商店审核，系统级横幅提醒最稳。
>   - **第二阶段**：如需原生体验，在 `clients/mobile/` 添加薄原生客户端，复用同一份 `SyncEnvelope` 接口。

## 2. 冲突合并规则（离线多端安全）

- **主协议**：`LWW`（Last-Write-Wins）+ `tombstone` 软删除（`deleted: true`）。
- 每个实体（`TodoRecord`、`TodoStepRecord`、`StockAlertRecord`）包含：
  - `id`: 全局唯一字符串（推荐 UUID）
  - `updated_at_ms`: Unix 毫秒时间戳
  - `updated_by`: 设备标识（如 `"mac-desktop"`, `"analysis-node"`, `"phone-pwa"`）
  - `deleted`: 软删除标记（同步删除而非直接丢记录，防止旧设备复活）
- **合并优先级**：`(updated_at_ms, updated_by)` 更大者胜出；Todo 内部 `steps` 单独做逐条 LWW 合并，避免多端同时勾不同步骤互相覆盖。

## 3. `SyncEnvelope` JSON 示例

```json
{
  "schema_version": 1,
  "device_id": "analysis-node",
  "exported_at_ms": 1798311300000,
  "todos": [
    {
      "id": "todo-001",
      "title": "盘前挂单检查",
      "notes": "关注沪深300ETF回调",
      "deadline_ms": 1798335000000,
      "remind_at_ms": null,
      "priority": "high",
      "is_pinned": true,
      "is_completed": false,
      "snoozed_count": 0,
      "source": "external_sync",
      "linked_alert_id": "alert-510300-buy",
      "steps": [
        {
          "id": "step-1",
          "title": "确认仓位上限",
          "is_done": false,
          "note": "",
          "updated_at_ms": 1798311300000,
          "updated_by": "analysis-node",
          "deleted": false
        }
      ],
      "updated_at_ms": 1798311300000,
      "updated_by": "analysis-node",
      "deleted": false
    }
  ],
  "stock_alerts": [
    {
      "id": "alert-510300-buy",
      "code": "510300",
      "market_symbol": "sh510300",
      "name": "CSI 300 ETF",
      "direction": "buy_below",
      "target_price": 3.95,
      "buffer_percent": 1.5,
      "planned_qty": "5000 shares",
      "thesis": "Support pullback entry",
      "tags": ["ETF", "buy"],
      "analysis_source": "analysis-node",
      "expires_at_ms": null,
      "repeat_policy": "every30_min",
      "is_enabled": true,
      "triggered_at_ms": null,
      "acknowledged_at_ms": null,
      "last_price": 3.978,
      "last_quote_at_ms": 1798311200000,
      "updated_at_ms": 1798311300000,
      "updated_by": "analysis-node",
      "deleted": false
    }
  ]
}
```

## 4. 传输层路线

1. **零服务器**：`LocalFileSyncTransport` —— 将 `sync_state.json` 放入 iCloud Drive / Syncthing / Dropbox（原子写 `*.tmp -> rename`），通过 `CHIME_SYNC_PATH` 指定。
2. **轻量 HTTP API**：任意后端（Rust `axum` / Cloudflare Worker + D1/R2 / 内网服务）暴露两个幂等接口即可：
   - `GET /v1/sync` → 返回最新 `SyncEnvelope`
   - `POST /v1/sync` → 运行 `merge_envelopes` 后返回合并结果
