# EchoIME 桌面端（`desktop/`）

纯 Rust + `Slint` 原生桌面应用（不依赖 WebView2 / 浏览器内核，零外部运行库依赖）：

- **独立原生 7 页窗口**：
  1. **概览**：节点状态、剪贴板/WebDAV/SSE 连通态、快捷录音与词库同步。
  2. **外观与输入**：小狼毫 4 套 EchoIME 配色主题 + 实时候选框预览 + 自动备份无损修改 YAML + 一键部署。
  3. **模型与优化**：万象 Octagram 简/繁语法模型一键下载与 `rime_ice.custom.yaml` 自动部署；在线 ASR/LLM 公开模板与自定义端点；4 个 `sherpa-onnx` 离线语音模型下载/切换与 CLI 路径配置；全局热键（默认 `Alt+V` 语音输入、`Alt+Q` 划词 AI 助手）与云端 AI 配置推送/拉取（默认剥离 API Key）。
  4. **AI 助手**：任意窗口划词按 `Alt+Q` 自动带入，内置 9 个快捷动作（翻译、润色、AI 帮回、提炼要点、改正式/委婉、整理成条、译日文、指令直出）、工作/熟人个人风格画像、SSE 流式输出与一键粘贴回原窗口。
  5. **文件互传**：跨设备文件收发（原生多选文件框）。
  6. **同步设置**：统一同步服务器（Basic / Bearer 令牌 + SSE 实时推送 + 独立端点覆盖）。
  7. **运行日志**：本地实时日志查看与数据目录快捷打开。
- **低内存托盘常驻**：启动默认驻留系统托盘，点击窗口关闭键销毁窗口释放显存/内存，双击托盘或右键「发送到」随时重新打开。
- **剪贴板自动推送重试**：推送遇到瞬时网络异常或 5xx 时按 1.5s / 4.0s 自动重试最多 2 次，期间有新复制立即顶替旧任务。

## 构建

```bash
cd desktop
# Linux 原生构建
cargo build --release

# Windows x86_64 交叉编译（需 mingw-w64 与 x86_64-pc-windows-gnu target）
cargo build --release --target x86_64-pc-windows-gnu
```

## 制作 Windows 安装包

在 Windows 上安装 [Inno Setup](https://jrsoftware.org/isinfo.php) 后，编译：

```bat
iscc desktop\installer\echoime-desktop.iss
```
