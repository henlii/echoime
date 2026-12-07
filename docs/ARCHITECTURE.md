# EchoIME 系统架构设计

本文描述 EchoIME（回响输入法）Android 端单 APK 架构与桌面端伴侣规划，供贡献者理解模块边界、数据流与协议约束。

## 1. 总体分层与目录边界

EchoIME 基于 `fcitx5-android` 单仓演化。为保持上游变更合并成本可控，主应用保留 Kotlin `namespace = "org.fcitx.fcitx5.android"`，仅将安装标识改为 `applicationId = "io.github.henlii.echoime"`，使 EchoIME 可与官方版 Fcitx5 同机安装。

EchoIME 新增业务代码统一收拢在 `app/src/main/java/org/fcitx/fcitx5/android/echoime/` 下，按职责分包：

| 包路径 | 所属层 | 职责 | 允许依赖 |
|---|---|---|---|
| `echoime/ui/` | 界面层 | 同步设置页、模型配置页、键盘内语音面板、翻译预览条 | `echoime/sync/`、`echoime/rime/`、`echoime/ai/`、`echoime/voice/` 公开入口与 `AppPrefs` |
| `echoime/rime/` | 领域/应用层 | 首次启动 `rime-ice` 解压、YAML 引导、调用 `Fcitx` 触发 Rime 部署与同步 | `core/Fcitx`、本地文件存储 |
| `echoime/sync/` | 基础设施/应用层 | SyncClipboard 客户端、Rime WebDAV 同步引擎、主备地址切换与 `WorkManager` 调度 | OkHttp、`ClipboardManager`、`echoime/rime/`、`AppPrefs` |
| `echoime/ai/` | 基础设施/应用层 | 可配置 ASR / LLM Profile 管理、OpenAI 兼容 HTTP/WebSocket 客户端、提示词模板执行 | OkHttp、`kotlinx.serialization`、`AppPrefs` |
| `echoime/voice/` | 基础设施/进程隔离层 | 录音采集、VAD 分段、在线/离线 ASR 路由，以及 `:voice` 独立子进程 `sherpa-onnx` 宿主 | Android `AudioRecord`、IPC（AIDL/Messenger）、`echoime/ai/`、`sherpa-onnx` |

约束：界面层不直接构造 OkHttp 请求或读写 Rime 数据目录；与 Fcitx5 C++ 内核的交互复用现有 `Fcitx` 接口，不随意新增 JNI 函数。

## 2. M1：单 APK 内嵌 Rime 与雾凇拼音

### 2.1 编译期合入 `:app`

上游 `plugin/rime` 不含 Kotlin 业务代码，仅包含 `plugin/rime/src/main/cpp/CMakeLists.txt` 与 Gradle 资源打包规则。EchoIME 直接在 `:app` 内完成 Rime 编入：

1. 在 `app/src/main/cpp/CMakeLists.txt` 中引入 `find_package(ECM MODULE)`，声明 `Rime_static`（链接预构建静态库 `librime.a`、`libglog.a`、`libleveldb.a`、`liblua_static.a`、`libmarisa.a`、`libopencc.a`、`libyaml-cpp.a` 与 `log`），以 `$<LINK_LIBRARY:WHOLE_ARCHIVE,Rime_static>` 暴露 `RIME_TARGET`，调用 `add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../../../../plugin/rime/src/main/cpp/fcitx5-rime ${CMAKE_CURRENT_BINARY_DIR}/fcitx5-rime)` 并安装基础 `rime-data` 资产。
2. 在 `app/build.gradle.kts` 的 `externalNativeBuild.cmake.targets` 中加入 `"rime"`，并配置：
   ```kotlin
   generateDataDescriptor {
       symlinks.put("usr/share/rime-data/opencc", "usr/share/opencc")
   }
   ```
3. `FcitxComponentPlugin` 自动将 `fcitx5-rime` 的配置、翻译与资产归并进 `:app/assets`，Gradle 自动将 `librime.so` 打进主 APK 的 `jniLibs`。

### 2.2 雾凇拼音（`rime-ice`）打包与首次启动引导

为避免 Git 仓库膨胀，本仓不跟踪 `rime-ice` 大体积词库压缩包，而是通过 `scripts/fetch-rime-ice.sh` 在构建前拉取并生成 `app/src/main/assets/echoime/rime-ice.zip`（已被 `.gitignore` 忽略）。

应用数据根目录由 `Fcitx.kt` 传入的 `extData`（`getExternalFilesDir(null) ?: filesDir`）决定，位于应用私有存储内，无需 SAF 授权或外置存储权限：

- Rime 用户目录：`<extData>/data/rime/`
- Rime 同步目录：`<extData>/data/rime/sync/`

首次启动时在 `Fcitx.kt` 的 `nativeStartup()` / `onFirstRun()` 执行引导：

1. 若 `<extData>/data/rime/` 中尚未存在 `rime_ice.schema.yaml`，且 APK 资产包含 `echoime/rime-ice.zip`，自动解压至 `<extData>/data/rime/`。
2. 若不存在 `default.custom.yaml`，写入最小默认方案（启用 `rime_ice`，默认候选页大小 `5`）。
3. 若不存在 `installation.yaml`，生成带有唯一且可在设置页修改的 `installation_id`（例如 `echoime-android-<短随机串>`），`sync_dir` 留空以保持默认 `<extData>/data/rime/sync/`。
4. 通过现有 Fcitx5 API 将默认启用输入法设为 `keyboard-us` 与 `rime`，随后触发一次部署。

### 2.3 零 JNI 触发 Rime 部署与同步

上游 `plugin/rime/src/main/cpp/fcitx5-rime/src/rimeengine.cpp` 的 `RimeEngine::setSubConfig(path, config)` 已原生支持两个控制路径：

- `path == "deploy"`：调用 `deploy()` 重新编译方案与词库。
- `path == "sync"`：调用 `sync(true)` 将本机用户词典快照导出至 `sync/<installation_id>/` 并合并同步目录中其他设备的 `.userdb.txt`。

Kotlin 层无需改动 `native-lib.cpp`，直接调用 `fcitx.setAddonSubConfig("rime", "sync", RawConfig())` 或 `fcitx.setAddonSubConfig("rime", "deploy", RawConfig())` 即可触发，不受当前激活输入法限制。

## 3. M1：内置双同步引擎

### 3.1 网络安全与主备切换公共层

- `AndroidManifest.xml` 声明 `android.permission.INTERNET`、`android.permission.ACCESS_NETWORK_STATE`，并配置 `android:networkSecurityConfig="@xml/network_security_config"`。由于 Android `network_security_config` 不支持按 CIDR 网段放行，需在说明文档与设置页明确提示：配置为允许明文 HTTP 以兼容用户自建的局域网或内网组网（Tailscale / EasyTier / WireGuard）同步端点，公网环境强烈建议用户填写 `https://`。
- 网络栈引入 `com.squareup.okhttp3:okhttp`（JDK `HttpURLConnection` 拒绝 WebDAV `PROPFIND` / `MKCOL` 动词，同时 OkHttp 复用于 M2 的 HTTP/WebSocket AI 接口）。
- 主备端点切换器（`EndpointFailover`）：每项同步服务支持填写「主服务器地址」与可选「备用服务器地址」（例如内网组网主链路与备用隧道链路）。单次请求优先连主地址，遇到连接超时、DNS 失败或 5xx 错误时自动回退备用地址，并在连续失败窗口内缓存当前健康地址以降低延迟。

### 3.2 内置 SyncClipboard 客户端

输入法拥有系统授予的前台 IME 剪贴板读取能力，因此内置客户端无需 Shizuku 或无障碍服务即可在输入法活跃期间完成剪贴板双向同步。

协议兼容标准 SyncClipboard Server（及 `Fcitx5-SyncClipboard` 兼容格式）：

- 鉴权：HTTP Basic Auth（`Authorization: Basic ...`）。
- 端点：`<base>/SyncClipboard.json`（元数据 JSON）与 `<base>/file/<dataName>`（二进制负载）。
- 元数据字段（使用 `kotlinx.serialization`，通过 `@JsonNames` 同时兼容新旧大小写键名）：
  - `type` / `Type`：`"Text"`、`"Image"`、`"File"`
  - `text` / `Clipboard`：文本正文或文件名预览
  - `hash`：大写十六进制 SHA-256；纯文本为 `SHA256(utf8Bytes)`，文件/图片为 `SHA256("$fileName|$contentSha256")`
  - `hasData`：是否附带二进制文件
  - `dataName` / `File`：附件文件名
  - `size`：字节大小
- 拉取流程：带 `If-None-Match: <lastETag>` 请求 `GET <base>/SyncClipboard.json`，收到 `304 Not Modified` 直接跳过；收到 `200` 时剥离可选 UTF-8 BOM 并解析 JSON，按需下载 `<base>/file/<dataName>` 并校验哈希。
- 推送与防回环：通过 `ClipboardManager.addOnUpdateListener` 监听剪贴板变更。
  - 若 `entry.sensitive == true`（系统标记为密码等敏感剪贴板项），直接跳过，绝不上传。
  - 写入刚从远端拉取的内容前记录 `(lastPulledHash, lastPulledTimestamp)`，监听回调命中相同哈希且在防抖时间窗内时跳过上传，阻断双端死循环。

### 3.3 内置 Rime WebDAV 词库同步

每个终端按自己的 `installation_id` 拥有独立子目录，避免多设备直接覆盖同一用户词典文件导致锁冲突或数据损坏：

```text
<webdav-base>/
├── <device-A-id>/
│   ├── installation.yaml
│   ├── user.yaml
│   └── rime_ice.userdb.txt
└── <device-B-id>/
    ├── installation.yaml
    ├── user.yaml
    └── rime_ice.userdb.txt
```

单次完整同步事务顺序：

1. 调用 `fcitx.setAddonSubConfig("rime", "sync", RawConfig())`，将本机最新用户词频导出到 `<extData>/data/rime/sync/<selfId>/`。
2. 对 WebDAV 服务端执行 `MKCOL <base>/<selfId>/`（已存在返回 405/301 视为成功），随后仅上传本机目录 `<selfId>/` 下文件（`PUT`），不覆盖其他设备目录。
3. 执行 `PROPFIND <base>/`（`Depth: 1`）枚举远端设备子目录，跳过 `<selfId>/`；对每个他机目录执行 `PROPFIND` + `GET`，仅下载变更或新增文件到本地 `<extData>/data/rime/sync/<otherId>/`。
4. 再次调用 `fcitx.setAddonSubConfig("rime", "sync", RawConfig())`，让 `librime` 将他机 `.userdb.txt` 合并进本机用户词典。

调度方式：通过 `androidx.work:work-runtime-ktx` 注册周期性同步任务（仅在有网络连接时运行，周期可配），并在设置页提供「立即同步」按钮与最近一次同步时间/结果回显。

## 4. M2：全可配置语音识别与大模型辅助

### 4.1 交互设计（键盘区内嵌）

语音与翻译交互保持在输入法窗口内完成，不跳转独立 Activity 打断当前聊天或文档上下文：

- **键盘内语音面板**：覆盖键盘按键区显示实时波形、转写中状态与快捷操作（清空、润色、发送/完成）。识别中间态通过 `InputConnection.setComposingText()` 实时上屏，句末或结束录音时调用 `commitText()` 定稿。
- **边写边译预览条**：在候选词栏上方增加会话级开关触发的翻译预览条，支持输入原文后实时预览目标语言译文并一键替换上屏。
- **双阶段语音流水线**：阶段一以低延迟 ASR（流式 WebSocket 或短分片音频接口）优先出字保证响应速度；阶段二按用户开关可选调用 LLM 做顺句、加标点、口语纠错或翻译。

### 4.2 零供应商绑定配置池

所有网络模型均由用户自行配置，应用不内置厂商密钥或强制端点：

- **ASR Profile 列表**：支持配置多个档案，每个档案包含名称、协议类型（`openai_audio` 对应 `/v1/audio/transcriptions`、`websocket_stream` 对应自定义流式语音协议、`local_offline` 指向 M3 端侧模型）、Base URL、API Key、Model 名称、语言提示与超时参数。支持设为主引擎与回退引擎。
- **LLM Profile 列表**：支持配置多个 OpenAI 兼容档案（Base URL 指向 `/v1/chat/completions`、API Key、Model 名称、Temperature 与超时），供文本润色、语音后处理和边写边译复用。
- **提示词模板**：内置「语音口语顺句加标点」「错别字纠错」「中英互译」默认模板，同时允许用户新增、编辑与切换自定义 Prompt。

## 5. M3：端侧离线语音与 `:voice` 进程隔离

实测多语种端侧语音模型（如 `sherpa-onnx` 的 SenseVoice INT8，模型文件约 239 MB）在 Android 运行时常驻内存可达 570 MB 至 730 MB（含）。若直接在输入法主进程加载，极易触发系统低内存查杀（LMK）导致键盘闪退或卡顿。

EchoIME 采用独立子进程与按需加载机制隔离风险：

1. **按需下载**：主 APK 不包含离线模型权重。用户可在设置页按需下载流式双语 `Zipformer INT8`（体积更小、支持逐字流式上屏）或 `SenseVoice INT8`（多语种与标点识别精度更高），下载后做 SHA-256 校验并存放于 `<extData>/models/asr/`。
2. **`:voice` 子进程宿主**：在 `AndroidManifest.xml` 中注册专用 `VoiceRecognitionService` 并声明 `android:process=":voice"`，通过 AIDL/Messenger 与主键盘进程通信，按固定 PCM 帧传输音频流并回传增量转写结果。
3. **空闲自动回收**：录音结束且超过空闲阈值（默认 30 秒）无新请求时，主进程解绑服务且 `:voice` 子进程主动退出并释放全部模型内存；下一次触发离线语音时按需拉起。
4. **自动回退**：用户启用了在线/局域网主 ASR 且本机已下载离线模型时，若主 ASR 建连超时或无网络，语音调度器自动降级到 `:voice` 本地模型继续完成转写。

## 6. 桌面端伴侣规划（Windows / Linux）

桌面端输入法内核（Windows 小狼毫 Weasel / Linux Fcitx5 + fcitx5-rime）本身已足够成熟，强行魔改 Windows TSF DLL 会引入极高的稳定性与签名维护成本。桌面端后续采用外挂伴侣形态：

- **不侵入内核**：保留原版 Weasel 与 Fcitx5-Rime，仅通过统一安装引导自动部署雾凇拼音与一致的默认配置。
- **轻量托盘伴侣**：跨平台系统托盘进程，统一承载 SyncClipboard 同步、Rime WebDAV 定时词库同步、全局快捷键语音转写（复用同一套可配置 ASR / LLM Profile 格式）与剪贴板历史，并将文本注入当前活动窗口。
