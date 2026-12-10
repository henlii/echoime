# EchoIME Sync Server (`echoime-sync-server`)

轻量单二进制 Rust 统一同步服务端，单端口承接：

- **剪贴板同步（SyncClipboard 兼容）**：`GET/PUT /SyncClipboard.json`、`GET/HEAD/PUT/DELETE /file/{name}`（自动清理不再被引用的旧剪贴板附件）。
- **Rime 词库与大文件中转（RFC 4918 WebDAV）**：`OPTIONS / PROPFIND / MKCOL / GET / HEAD / PUT / DELETE / MOVE / COPY / PROPPATCH`，映射到 `<data_dir>/dav/`，与 `<data_dir>/clipboard/` 物理隔离，兼容 EchoIME、EchoIME Companion 与 `rclone`。
- **SSE 实时推送**：`GET /api/v1/events`，剪贴板更新或收件箱到达新文件时毫秒级广播。
- **文件传输实时在线与零落盘流式中转**：`GET /api/v1/transfer/stream`（在线状态与信令推送）、`GET /api/v1/transfer/peers`、`POST /api/v1/transfer/signal`、`POST /api/v1/transfer/relay/send` ↔ `GET /api/v1/transfer/relay/recv/{stream_id}`（纯内存管道实时转发，不写磁盘、不保留文件）。
- **后台自动清理**：每小时清理超过 `transfer_ttl_hours` 的中转文件与残留临时文件，不动 Rime 词库目录。

## 构建与运行

```bash
cd server
cargo build --release
cp config.example.toml config.toml
chmod 600 config.toml
./target/release/echoime-sync-server --config config.toml
```

也支持环境变量覆盖：`ECHOIME_BIND`（逗号分隔）、`ECHOIME_DATA_DIR`、`ECHOIME_USER`、`ECHOIME_PASS`、`ECHOIME_TOKEN`。

## 安全建议

- 仅绑定局域网或加密组网（如 WireGuard / Tailscale / EasyTier）地址；若需公网访问，请在前面加 HTTPS 反向代理。
- 必须配置 Basic Auth（`username` + `password`）或 `token`，服务端拒绝无认证启动。
