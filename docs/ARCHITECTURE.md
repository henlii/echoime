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
- 主备端点切换器（`EndpointFailover`）：同步服务支持统一填写一套「主服务器地址 / 备用服务器地址 / 用户名与密码（或留空用户名填访问令牌走 Bearer 认证）」，也保留折叠的独立覆盖项以兼容外部第三方 SyncClipboard / WebDAV 服务端。单次请求优先连主地址，遇到连接超时、DNS 失败或 5xx 错误时自动回退备用地址，并在连续失败窗口内缓存当前健康地址以降低延迟。
- 统一 Rust 同步服务端（`server/`，`echoime-sync-server`）：单二进制轻量服务，单端口同时提供 `/api/v1/health` 探测、`/SyncClipboard.json` 与 `/file/{name}`（写入 `<data_dir>/clipboard/` 并自动清理孤儿附件）、RFC 4918 WebDAV（映射 `<data_dir>/dav/`，与剪贴板磁盘物理隔离，承接 Rime 词库与 `echoime-transfer/` 大文件中转并兼容 `rclone`）、`/api/v1/events` SSE 实时推送（剪贴板与收件箱秒级到达，客户端遇 404/405 自动回退轮询）以及每小时后台过期中转文件清理（绝不触碰 Rime 词库目录）。
- 桌面端独立输入法（`desktop/`，`echoime-companion` + `echoime-core` + `wowtype-core` + 64/32 位 `echoime-tsf`）：基于纯 Rust 拼音引擎核心（`desktop/third_party/wowtype-core/`，MIT OR Apache-2.0，零 C++ 运行时依赖，内置音节图、束搜索、原生拼写容错与纠错、词级二元语言模型 `words.lm`、字级神经重排模型 `nnlm.bin`、7 种双拼方案、16 组模糊音与 OpenCC 简繁转换）、统一 `IpcRouter<WowTypeEngine>` 路由层、Linux 交叉编译的独立 64/32 位 Windows TSF 插件（保持零重启升级）、Direct2D/DirectWrite 分层透明渲染层与 WebView2 微信极简风设置中心（全部输入设置与常用语内存即时生效，无重新部署卡顿；用户词库存于 `%APPDATA%\EchoIME\wowtype/`，自动迁移历史 Rime `.userdb.txt` 并经 WebDAV 与多端增量同步），并附带 Windows Inno Setup 6 图形化安装脚本（`desktop/installer/echoime-desktop.iss`）与一键打包脚本（`scripts/package-windows-desktop.sh`）。
- Android 端内置拼音引擎（`app/src/main/cpp/wowtype/`，`libwowtype.so`）：同源静态链接 `wowtype-core v0.7.18`（`libwowtype_core.a`），以原生 `fcitx5` 输入法插件形式接入 `fcitx5-android`，支持 `mmap` 零堆内存词库快照、原生拼写纠错、`words.lm` + `nnlm.bin` 整句重排、长按忘词、设置内存即时生效与跨端 WebDAV `echoime_wowtype.user.tsv` 同步（首次启动自动迁移旧 Rime `.userdb.txt`）。
- 分类词库与热词自动更新（`scripts/curate-dicts.py` + `.github/workflows/update-dicts.yml` + `wowtype-core` `extra_lexicon` 只读叠加层）：每周由 GitHub Actions 从开源词库整理分类词库并发布到独立非 latest 的 `dict-packs-latest` Release（受 30 天冷却期、单次最多新增 1 个候选分类与只增不减策略约束，避免分类列表频繁变动）；Windows 与 Android 端均支持按需开关各分类、24 小时静默增量拉取并合并写入只读 `extra_dicts.tsv` 实时热重载，与可写的 `user.tsv` / WebDAV 同步完全隔离。
- 双端一致的双向上下文与神经联想（`wowtype-core` `nnlm.rs` + `desktop/tsf/` + `wowtype.cpp` + `EchoPredictionController`）：Windows TSF（`ITfRange`）与 Android（`InputConnection`）均读取输入框真实光标前文（最多 160 字，经句末/32 字块对齐截断至 96 字以稳定 KV 缓存）与光标后文（最多 24 字，取首部 6 字参与 NNLM 联合重排、`nnlm_rerank = 14`），密码/敏感框自动清空；Android 预测栏优先接入 `wowtype` 实时神经联想 `associate_with_right`（支持标点后衔接与右文去重），保证双端输入与预测手感一致。
- 路线 A 纯净自研候选排序、学习与语言模型体系（`wowtype-core`）：
  - **学习与纠偏**：支持 2 次快速学词、长句自动拆解 2～4 字新子词、简拼/前缀/T9 键选置顶（`history.tsv` `k` 行）、跳过/退格回滚惩罚（`r` 行，驱动 `user_word_rollback_score`）与持久化退格改选纠偏对（`c` 行）；密码框（`NO_LEARN` / `try_input_sensitive`）自动禁学并清空查询快照；中英混排增加误劫持护栏。
  - **23 维特征、动态束宽与轻量 GBDT 精排**：补齐全部 23 维排序特征，束搜索采用 WarmUp-Cosine 动态束宽调度（`scheduled_beam_size`），内置零依赖纯 Rust 轻量 GBDT 精排模型（`data/ltr_gbdt.json`，开源数据独立训练，严格 JSON 拓扑校验）。
  - **独立高频简拼索引与口语词库校准**：内嵌零磁盘 I/O 的高频简拼优先索引（`jianpin_dict.rs` + `data/jianpin_priority.tsv`，仅作用于无冲突纯简拼且低于用户个人学习），同步校准口语词与分类词库分源词频上限。
  - **三元语言模型、半句联想与可选 LLM 重排**：向后兼容 `WTLM v1` 并扩展 `WTLM v2` 紧凑三元表（`wordlm.rs`）；半句联想融合三元显式召回、口语短语尾词续写与单字补全罚分校准；提供默认关闭、无固定厂商绑定、200 ms 硬超时的可选 OpenAI 兼容 LLM 候选重排接口（`cloud_rerank.rs` + `wowtype_engine_set_cloud_rerank`，ABI 1.22），外发前自动脱敏左文并限制仅允许 `http://`/`https://`。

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
  - 自动推送遇到瞬时网络异常或 HTTP 5xx 时按 1.5 秒、4 秒短退避重试最多 2 次；期间有新复制或配置变更时立刻终止旧条目并改推最新内容，401/403 认证错误不重试。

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

调度方式：通过 `androidx.work:work-runtime-ktx` 注册周期性同步任务（仅在有网络连接时运行，周期可配），并在设置页提供「立即同步」按钮与最近一次同步时间/结果回显。为兼容锁屏 Direct Boot 模式，`AndroidManifest.xml` 移除了 `WorkManagerInitializer` 自动初始化，改由 `FcitxApplication` 实现 `Configuration.Provider`，仅在设备解锁后的常规模式下按需初始化 WorkManager。

### 3.4 默认交互与键盘外观

EchoIME 面向中文日常输入内置了两套随系统日夜切换的主题（`EchoLight` / `EchoDark`），默认开启圆角独立键帽、顶部居中次级符号（微信输入法风格）与顶部常驻工具栏，并对 26 键全键盘做了快捷交互适配：

- **4 行键位排布与零死区热区**：默认竖屏键盘高度 `28%`、顶部工具栏 `40dp`；第 1–3 行字母键全大写显示于下方、顶部居中浅灰色显示数字与常用符号（上滑输入数字符号、下滑输入大写字母；大写键第 1 次点击单次大写、第 2 次点击锁定全部大写、第 3 次取消；退格键上滑清空光标前全部字符）；第 4 行左起 `123`（数字九宫格）、`😊`（表情/符号面板，长按弹快捷菜单）、`，/。`（白键帽，按出逗号、上滑出句号）、`空格`（白键帽居中麦克风图标，按住录音、上滑取消、松开转文字，支持设置页开启分段实时上屏预览）、`中/英`（白键帽双语切换矢量图标，点击即时切换中英文，长按弹输入法选择器）、`换行/发送`（跟随主题强调色键帽）。默认开启 `expandKeypressArea` 与最近键兜底，所有按键四周间隙及第二行 `A`/`L` 两侧留白均计入可点击热区，同时视觉上保持独立分割。
- **单一系统键盘**：在 Android 14+ 上清空动态多语言 subtype，仅向系统暴露 `res/xml/input_method.xml` 中的唯一统一键盘（`isAsciiCapable=true`），系统设置与切换器只显示 1 个 EchoIME，中英文切换完全在键盘内完成。
- **候选栏横向滚动与四层综合短句预测**：`HorizontalCandidateComponent` 使用横向 `LinearLayoutManager`，候选词以空白分隔、支持流畅左右滑动并按需通过 `fcitx.getCandidates(offset, limit)` 动态分页加载更多候选词，同时保留右侧展开网格按钮（预测态右侧显示 `×` 关闭按钮）。`EchoPredictionController` 结合输入框光标前后文（含逗号/冒号/句末标点识别）、近期非敏感剪贴板与输入场景，按四层顺序融合预测：① `EchoClipboardPredictor` 结构化直推验证码/手机号/链接/邮箱/单号/地址；② `EchoPredictionHistoryStore` 本地 SQLite 个人历史短句与标点衔接库（时间衰减 + 同应用加权，密码框与隐私模式自动停记）；③ `EchoColloquialPhraseBank` 轻量日常口语短句衔接库 + `EchoLocalPredictor` C++ `libime` 2～3 步束搜索短语补全；④ 可选的 `EchoLlmClient.predictShortSentences` 云端快模型异步补位（默认关闭，支持单独指定快模型与剪贴板二次授权，发出前自动遮蔽长数字、邮箱与密钥特征，断网自动回退前三层）。
- **全键盘区左右滑移光标**：单指在键盘按键区水平滑动即可连续移动输入光标；自动避开退格键滑动删除、字母键上下滑与双手快速连打。
- **可自定义胶囊快捷栏与功能区**：顶部左侧为 EchoIME Logo 胶囊按钮，点击展开功能区；默认快捷栏为 `AI、表情、剪贴板、编辑、撤销` 且默认采用纯图标胶囊模式（可在虚拟键盘设置或功能区编辑栏切换是否显示文字）；编辑区采用简洁横线分隔已固定条与全部功能网格，支持增删与长按拖拽排序。

### 3.5 跨设备文件传输与同步网络节点

EchoIME 区分「10 MB 以内自动剪贴板同步」与「超 10 MB / 多文件按需选节点传输」，复用既有 SyncClipboard 与 WebDAV 同步网络，本地不维护历史数据库：

- **剪贴板自动同步上限（10 MB）**：
  - SyncClipboard 自动推送与自动轮询仅处理不大于 10 MB 的文本或附件；复制超过 10 MB 的本地内容静默不同步，远端推来大于 10 MB 的附件时自动轮询静默跳过不下载（不打扰输入），仅在「文件传输」页保留文件名与体积提示，由用户按需点击手动拉取。
- **同步网络设备节点协议（WebDAV `echoime-transfer/`）**：
  - 所有接入同一同步网络的设备共用 `echoime-transfer/` 命名空间（`RimeWebDavSyncEngine` 显式跳过该目录，且禁止将本机 `installation_id` 设为 `echoime-transfer`）：
    - `echoime-transfer/_nodes/<nodeId>.json`：EchoIME 与桌面同步端上报的设备节点元信息（`nodeId`、`displayName`、`platform`、`app`、`lastSeenMs`）。
    - `echoime-transfer/inbox/<nodeId>/`：发给指定目标节点的专属收件箱。
    - `echoime-transfer/shared/`：公共中转目录（所有接入同步网络的设备均可访问）。
  - 节点发现同时合并 `_nodes/<nodeId>.json` 注册节点与 WebDAV 根下既有的 Rime 同步设备目录，因此已接入同步网络的电脑端无需额外部署新服务即可作为目标节点被选中。
- **三个统一入口**：
  1. **键盘内一键发图**：SyncClipboard 自动拉取到不大于 10 MB 的远端图片或文件时，流式缓存到本地私有目录（仅保留最新 1 条，新到即淘汰旧缓存），在键盘顶部建议条弹出快捷芯片，并在剪贴板面板提供快捷入口。点击后通过已注册的 `FileProvider`（`${applicationId}.echoime.fileprovider`）配合 `InputConnectionCompat.commitContent()` 直接向微信、QQ、Telegram 等聊天框发图；不支持图片直插的输入框自动提示并跳转文件传输页。
  2. **应用内「文件传输」页（`EchoTransferFragment`）**：支持修改本机节点显示名称、按需选择目标节点发送文件、手动拉取超过 10 MB 的远端剪贴板大文件、查看并操作最新 1 条 SyncClipboard 缓存（保存至 `Pictures/EchoIME` 或 `Download/EchoIME`、打开、转发、清除）、点击在线/已知节点直传，以及实时读取、下载与删除「发给本机」收件箱与「公共中转」文件。
  3. **系统分享接收页（`ShareTransferActivity`）**：接收外部应用的 `ACTION_SEND` 与 `ACTION_SEND_MULTIPLE`，严格校验 `content://` 协议并剥离 `userId@` 前缀拦截归属本应用自身的私有 `ContentProvider`；单文件不大于 10 MB 且已配 SyncClipboard 时快捷推送，大于 10 MB 或多文件则弹窗列出同步网络内所有节点由用户手动点选后再流式传输。

## 4. M2：全可配置语音识别与大模型辅助

### 4.1 交互设计（键盘区内嵌）

语音与翻译交互保持在输入法窗口内完成，不跳转独立 Activity 打断当前聊天或文档上下文：

- **键盘内嵌 AI 助手面板（`EchoAiAssistantWindow`）**：在快捷栏「AI」一键展开，无需切出当前应用即可完成随手翻译（中↔英/日）、一键润色与改语气（纠错顺句、更正式、更委婉、整理成条）、联动跨端剪贴板的「AI 帮回 / 提炼要点」及指令直出；`EchoLlmClient` 支持 SSE 流式逐字预览（不兼容网关自动回退整包），底部提供防误删替换原文、追加上屏、复制与重试，密码框自动禁止读取正文。其中「AI 帮回」首条为「你的习惯」，按「对方消息语气分桶（工作/熟人）→ 当前 App 历史先验 → 输入框类型」自动匹配，并支持在设置页一键总结或编辑个人说话风格画像（优先套用画像、不上传原始历史短句）。
- **独立在线模型管理页（`EchoOnlineModelsFragment`）**：集中管理在线 ASR 与 LLM 端点配置，内置常用公开 OpenAI 兼容模板并支持自定义端点预设增删改与一键切换；跨主机套用公开模板时自动清空旧 API Key 防止误发。
- **双阶段语音流水线**：阶段一以低延迟 ASR（流式 WebSocket 或短分片音频接口）优先出字保证响应速度；阶段二按用户开关可选调用 LLM 做顺句、加标点、口语纠错或翻译。

### 4.2 零供应商绑定配置池

所有网络模型均由用户自行配置，应用不内置厂商密钥或强制端点：

- **ASR Profile 列表**：支持配置多个档案，每个档案包含名称、协议类型（`openai_audio` 对应 `/v1/audio/transcriptions`、`websocket_stream` 对应自定义流式语音协议、`local_offline` 指向 M3 端侧模型）、Base URL、API Key、Model 名称、语言提示与超时参数。支持设为主引擎与回退引擎。
- **LLM Profile 列表**：支持配置多个 OpenAI 兼容档案（Base URL 指向 `/v1/chat/completions`、API Key、Model 名称、Temperature 与超时），供文本润色、语音后处理和边写边译复用。
- **提示词模板**：内置「语音口语顺句加标点」「错别字纠错」「中英互译」默认模板，同时允许用户新增、编辑与切换自定义 Prompt。

## 5. M3：离线模型管理、`:voice` 独立推理进程与 Rime 语法模型

为避免主 APK 体积膨胀与大内存模型拖垮输入法主进程，EchoIME 通过统一「离线模型管理页」（`EchoOfflineModelsFragment`）与独立 `:voice` 子进程落地端侧模型能力：

1. **构建期按需拉取运行时**：主仓不提交大体积 `.aar`；构建前通过 `scripts/fetch-sherpa-onnx.sh` 拉取官方 `sherpa-onnx-static-link-onnxruntime-2.0.3.aar` 至 `app/libs/`（已由 `.gitignore` 忽略）。
2. **统一离线模型管理（应用私有目录，卸载自动清除）**：
   - `EchoOfflineModelCatalog` 收录 4 个精选端侧语音模型（`X-ASR 160ms 中英流式+标点`、`SenseVoice FunASR-Nano`、`Moonshine Base 中文量化版`、`Zipformer-zh-14M`）与 2 个 Rime 万象拼音语法模型（`wanxiang-lts-zh-hans.gram`、`wanxiang-lts-zh-hant.gram`），并支持自定义下载镜像前缀。
   - `EchoOfflineModelManager` 负责流式下载、防 tar-slip 路径穿越解压（`commons-compress`）、FP32 冗余权重清理、启用切换与删除；所有模型存于应用私有目录（`filesDir/echoime/models/asr/` 与 `<extData>/data/rime/`）并在 `full_backup_content.xml` / `data_extraction_rules.xml` 中排除云备份，卸载 App 时系统同步彻底清理。
3. **`:voice` 子进程宿主、真流式低延迟与在线/离线切换**：
   - `EchoOfflineAsrService` 声明于 `android:process=":voice"`，按下录音时后台自动预热进程与模型，对 `ONLINE_TRANSDUCER` 流式模型每 160 ms 增量送帧解码（松手仅冲刷 0.35 秒尾音），不大于 192 KB 的短语音直接经 Binder 传递跳过磁盘 I/O，闲置 5 分钟自动卸载模型释放内存；`EchoAudioRecorder` 在锁外执行停录与线程回收，消除停录等待。
   - 用户可在「语音与 AI」设置页随时切换「在线语音接口（ASR API）」或「离线端侧模型」，并在已安装的端侧模型间切换。
4. **Rime 万象语法模型（Octagram）**：复用随包内置的 `librime-octagram` 能力，`RimeGrammarManager` 以带起止标记的受控补丁块写入 `rime_ice.custom.yaml` 并调用 `RimeSyncController.triggerDeploy()` 自动重新部署，删除时同步清除配置并恢复默认。

## 6. 桌面端架构（Windows：C++ 小狼毫 + Rust 伴侣）

Windows 输入法天然分为「注入各应用的 TSF 输入外壳」与「后台同步/传文件/界面/AI 大脑」两层，与 Android 端的「C++ 引擎 + Kotlin 业务与界面」保持对称：

- **底层打字外壳（C++，复用原版小狼毫 Weasel）**：保留原版 Weasel 的 TSF 模块与 `librime.dll`，确保全屏游戏、浏览器、UWP 沙箱应用与管理员窗口的打字稳定性，不自行重写 TSF 外壳。
- **核心伴侣进程（Rust，`desktop/echoime-companion`）**：编译为单文件原生 Windows GUI 可执行程序（无黑框、零外部运行库依赖、约 2–3 MB），在交互式用户桌面会话（Console Session 1）常驻运行：
  - **系统托盘与原生剪贴板监听**：专用 Win32 消息循环线程通过 `AddClipboardFormatListener` 监听 `WM_CLIPBOARDUPDATE`，支持文本（`CF_UNICODETEXT`）、图片（`PNG` / `CF_DIB`）与单文件（`CF_HDROP`），并自动识别 `ExcludeClipboardContentFromMonitorProcessing` 等敏感标记跳过密码管理器内容。
  - **100% 协议互通**：复用与 Android 端完全一致的主备端点故障转移（60 秒粘滞、401/403 不误切）、SyncClipboard（`<= 10 MB` 自动同步、`> 10 MB` 静默跳过并支持按需手动下载）、Rime WebDAV 按设备分目录同步（静默调用 `WeaselDeployer.exe /sync` 并显式跳过 `echoime-transfer/`）以及同步网络设备节点协议（`echoime-transfer/_nodes/<nodeId>.json` 心跳、`inbox/<nodeId>/` 到达气泡通知与 `shared/` 公共中转）。
  - **本地管理面板**：仅绑定 `127.0.0.1:<port>` 并强制每次启动随机 32 字节会话令牌 + `HttpOnly; SameSite=Strict` Cookie + 回环 `Origin` 校验，密码绝不回显；内嵌与 Android 端风格一致的圆角白卡日夜界面与分块带图 `!` 说明弹窗，支持右键「发送到」快捷选节点传文件。
  - **演进路径**：Rust 核心层可直接复用于 Linux 桌面伴侣；后续需要把剪贴板发图芯片或边写边译嵌入桌面候选栏时，再在二期按需通过 Rust Direct2D 扩展候选窗或与小狼毫服务端联动。
