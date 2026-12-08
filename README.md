# EchoIME（回响输入法）

面向中文多端用户的开源输入法项目。Android 端基于 [fcitx5-android](https://github.com/fcitx5-android/fcitx5-android) 构建，将 Rime 引擎、雾凇拼音初始词库、跨设备剪贴板同步、WebDAV 词库同步以及全可配置的语音与大模型能力打包为单个 APK，开箱可用且不绑定任何云服务商。

- 仓库地址：https://github.com/henlii/echoime
- 开源协议：[GPL-3.0](LICENSE)（上游组件归属见 [NOTICE](NOTICE)）
- 架构设计：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)

## 目标与范围

### 包含

- **单 APK 内置 Rime 与雾凇拼音**：将 `librime` 与 `fcitx5-rime` 直接编入主应用，首次启动自动初始化 `rime-ice` 全拼方案，无需额外安装 Rime 插件 APK。
- **内置跨设备同步与文件传输**：主应用内直接集成 SyncClipboard 客户端（10 MB 以内自动同步，超过 10 MB 静默跳过并支持按需手动拉取）、Rime WebDAV 按设备分目录词库同步与同步网络节点文件传输（支持主备服务器地址自动切换），无需 Shizuku、SAF 授权或外部同步工具。
- **日夜现代界面与分块图文说明**：内置 `EchoLight` / `EchoDark` 日夜圆角键帽主题、全局分组圆角设置卡片与每个配置分块的 `!` 带图说明弹窗。
- **全可配置语音与 AI 能力**：支持用户自带任意 OpenAI 兼容语音识别接口、流式 WebSocket ASR 与 OpenAI 兼容大模型接口，提供键盘内非跳转语音输入、文本润色纠错与候选栏上方「边写边译」。
- **端侧离线语音识别**：支持按需下载本地 `sherpa-onnx` 模型（运行于独立 `:voice` 子进程并空闲自动回收），在线接口不可用时自动切回本地识别。
- **包名独立共存**：采用 `io.github.henlii.echoime` 作为 `applicationId`，可与官方 `org.fcitx.fcitx5.android` 同机并存。

### 不包含

- 不自建或绑定专有云端账号、闭源语音服务或收费中转 API。
- 不将数百 MB 的离线语音模型直接打进默认 APK 安装包。
- 不修改 Windows 小狼毫（Weasel）TSF 内核 DLL；桌面端后续通过外挂轻量托盘伴侣配合原生 Weasel / Fcitx5 补齐语音、AI 与同步体验。

## 路线图

- [x] **M1：基础输入、双同步、文件传输与界面美化单 APK** — 独立包名构建；内置 Rime 与首次启动自动部署雾凇拼音；内置 SyncClipboard（10 MB 自动上限、主备地址、防回环与敏感内容过滤）；内置 Rime WebDAV 按设备分目录同步与同步网络节点文件传输；现代日夜分组卡片 UI 与分块带图 `!` 说明弹窗。
- [ ] **M2：可配置语音输入与大模型辅助** — 键盘内嵌非跳转语音面板（流式上屏）；多配置 ASR（OpenAI Audio API / WebSocket）与 LLM（Chat Completions + 自定义提示词）管理；文本润色纠错与会话级「边写边译」预览条。
- [ ] **M3：端侧离线语音与自动回退** — 独立 `:voice` 进程集成 `sherpa-onnx`；模型按需下载与校验；空闲自动销毁释放内存；在线 ASR 故障时自动回退至端侧离线模型。
- [x] **桌面伴侣首版（Windows C++ 小狼毫 + Rust 伴侣）** — `desktop/` Rust 原生单文件托盘伴侣，配合原版小狼毫（Weasel），统一承载 10 MB 剪贴板同步、WebDAV 词库同步、同步网络节点发现与双向传文件及带图 `!` 说明的本地管理面板；二期按需扩展候选窗与语音/AI。

## 系统结构

| 模块 | 路径 | 职责 |
|---|---|---|
| Android 主应用 | `app/` | IME 服务、键盘界面、内置 Rime 编译目标、EchoIME 同步、文件传输与 UI 扩展 |
| 桌面端伴侣 | `desktop/` | Rust 单文件 Windows 托盘伴侣（系统托盘、原生剪贴板监听、Rime WebDAV 同步、节点双向传文件与本地管理面板） |
| Fcitx5 核心库 | `lib/fcitx5`、`lib/fcitx5-lua`、`lib/libime`、`lib/fcitx5-chinese-addons` | 上游 Fcitx5 引擎、Lua 支持与中文基础设施 |
| Rime 源码子模块 | `plugin/rime/src/main/cpp/` | `fcitx5-rime` 与基础 Rime 数据子模块，由 `:app` 直接引用编译 |
| Gradle 构建约定 | `build-logic/` | SDK/NDK/CMake 版本定义与组件打包插件 |
| 架构与技术文档 | `docs/` | 面向贡献者的系统设计与协议说明 |

新增 EchoIME 业务代码统一放在 `app/src/main/java/org/fcitx/fcitx5/android/echoime/` 下，按 `rime/`、`sync/`、`ai/`、`voice/`、`ui/` 分包：界面层只通过各领域服务入口交互，不直接访问底层网络或文件系统。详细分层与数据流见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 构建与验证

### 依赖环境

版本要求定义于 [Versions.kt](build-logic/convention/src/main/kotlin/Versions.kt)：

- JDK 17（构建 Gradle）
- Android SDK：`platforms;android-36`、`build-tools;36.1.0`、`ndk;28.0.13004108`、`cmake;3.31.6`
- 宿主机工具：`extra-cmake-modules`、`gettext`（Debian/Ubuntu 可用 `sudo apt install extra-cmake-modules gettext`）

### 拉取源码与必需子模块

本仓库仅需初始化核心与 Rime 相关的 10 个子模块（无需拉取韩语、日语等独立语言插件），且必须递归拉取嵌套子模块（`yoga`、`kenlm`）：

```bash
git clone https://github.com/henlii/echoime.git
cd echoime
git submodule update --init --recursive \
  lib/fcitx5/src/main/cpp/fcitx5 \
  lib/fcitx5/src/main/cpp/prebuilt \
  lib/fcitx5-lua/src/main/cpp/fcitx5-lua \
  lib/libime/src/main/cpp/libime \
  lib/fcitx5-chinese-addons/src/main/cpp/fcitx5-chinese-addons \
  plugin/rime/src/main/cpp/fcitx5-rime \
  plugin/rime/src/main/cpp/rime-prelude \
  plugin/rime/src/main/cpp/rime-essay \
  plugin/rime/src/main/cpp/rime-luna-pinyin \
  plugin/rime/src/main/cpp/rime-stroke
```

### 配置 SDK 并编译单 ABI 调试包

在仓库根目录创建 `local.properties` 指定 `sdk.dir`，随后编译目标架构（模拟器常用 `x86_64`，真机常用 `arm64-v8a`）：

```bash
echo "sdk.dir=$ANDROID_HOME" > local.properties
./gradlew :app:assembleDebug -PbuildABI=x86_64
```

产物输出在 `app/build/outputs/apk/debug/`。

## 许可证与上游致谢

本项目遵循 [GNU General Public License v3.0](LICENSE)。完整上游依赖、许可升级依据与致谢列表见 [NOTICE](NOTICE)。
