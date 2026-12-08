# EchoIME 桌面端（`desktop/`）

纯 Rust + `Slint` 原生桌面应用（不依赖 WebView2 / 浏览器内核，零外部运行库依赖）：

- **独立原生多页窗口**：概览、小狼毫外观与输入（内置 4 套 EchoIME 配色主题 + 实时候选框预览 + 自动备份无损修改 YAML + 一键部署）、跨设备文件互传（原生多选文件框）、统一同步服务器设置（Basic / Bearer 令牌 + SSE 实时推送）、运行日志。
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
