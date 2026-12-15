/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import org.fcitx.fcitx5.android.R

/**
 * EchoIME 各设置分块的图文说明目录：
 * 使用直白中文解释每项配置的作用与注意事项，配套日夜自适应矢量示意图。
 */
object EchoHelpCatalog {

    val HOME_FCITX = EchoHelpSection(
        title = "Fcitx 输入引擎",
        subtitle = "管理底层输入法内核、输入方案与附加功能",
        illustrationRes = R.drawable.illus_echo_home_overview,
        items = listOf(
            EchoHelpItem(
                title = "全局选项",
                detail = "控制切输入法、翻页方式、候选词排序与引擎全局行为。"
            ),
            EchoHelpItem(
                title = "输入法",
                detail = "查看和排序已启用的输入方案；EchoIME 首次启动会自动准备好雾凇拼音（rime_ice）和英文键盘。"
            ),
            EchoHelpItem(
                title = "附加组件",
                detail = "管理内置 Rime 引擎、剪贴板、快捷短语等底层模块的参数。"
            )
        )
    )

    val HOME_ANDROID = EchoHelpSection(
        title = "EchoIME 界面与同步",
        subtitle = "键盘外观、手势、云同步与跨设备传文件都在这里",
        illustrationRes = R.drawable.illus_echo_home_overview,
        items = listOf(
            EchoHelpItem(
                title = "主题与虚拟键盘",
                detail = "切换 EchoLight/EchoDark 日夜皮肤，调整键帽高度、滑动手势、震动与按键音。"
            ),
            EchoHelpItem(
                title = "候选词栏与剪贴板",
                detail = "设置候选栏字号、单行/展开显示、剪贴板快捷建议条与密码保护。"
            ),
            EchoHelpItem(
                title = "云同步",
                badge = "推荐先配",
                detail = "配置 SyncClipboard 剪贴板同步和 Rime WebDAV 词库同步，支持主备地址自动切换。"
            ),
            EchoHelpItem(
                title = "文件传输",
                badge = "跨设备",
                detail = "10 MB 以内走剪贴板自动同步，超过 10 MB 或多文件按需选同步网络设备节点直传。"
            ),
            EchoHelpItem(
                title = "表情符号 / 插件 / 高级",
                detail = "调整符号面板、导入导出用户词库与配置备份。"
            )
        )
    )

    val SYNC_CLIPBOARD = EchoHelpSection(
        title = "SyncClipboard 剪贴板同步",
        subtitle = "10 MB 以内自动同步，超过 10 MB 静默跳过不打扰",
        illustrationRes = R.drawable.illus_echo_clipboard_sync,
        items = listOf(
            EchoHelpItem(
                title = "主 / 备服务器地址",
                badge = "自动切换",
                detail = "填你的 SyncClipboard 服务地址（例如内网组网地址）。主地址超时或报错时自动切到备用地址，公网环境建议用 https://。"
            ),
            EchoHelpItem(
                title = "用户名与密码",
                detail = "使用 HTTP Basic Auth 认证；密码仅保存在本机应用私有目录，不会明文展示。"
            ),
            EchoHelpItem(
                title = "自动推送与轮询间隔",
                detail = "开启后复制文字会自动上传，并按设定秒数（2 至 300 秒）拉取其他设备的新剪贴板；系统标记的密码项会自动跳过。"
            ),
            EchoHelpItem(
                title = "自动下载文件 / 图片",
                badge = "<= 10 MB",
                detail = "仅自动拉取不大于 10 MB 的远端图片或文件并弹出键盘一键发图芯片；超过 10 MB 静默不下载，可在「文件传输」页按需手动拉取。"
            ),
            EchoHelpItem(
                title = "测试连接与立即拉取",
                detail = "填完地址和账号后先点「测试连接」确认通畅，再点「立即拉取」验证数据。"
            )
        )
    )

    val SYNC_RIME_WEBDAV = EchoHelpSection(
        title = "Rime WebDAV 词库同步",
        subtitle = "按设备 ID 分目录同步，多设备共用词频互不覆盖",
        illustrationRes = R.drawable.illus_echo_rime_webdav,
        items = listOf(
            EchoHelpItem(
                title = "主 / 备 WebDAV 地址",
                badge = "自动切换",
                detail = "填写 WebDAV 同步根目录地址，支持主备自动回退；跨设备文件传输也复用这个地址。"
            ),
            EchoHelpItem(
                title = "设备 ID（installation_id）",
                badge = "每机唯一",
                detail = "每台手机和电脑各自独立一个子目录存放词库快照，同步时只上传自己目录、合并他机目录，不会互相覆盖。不能填 echoime-transfer。"
            ),
            EchoHelpItem(
                title = "自动同步间隔",
                detail = "联网后按设定分钟数（15 至 1440 分钟）后台自动导出、上传、拉取并合并词频。"
            ),
            EchoHelpItem(
                title = "立即同步与重新部署",
                detail = "「立即同步」马上跑一次完整同步；修改词库或方案后点「立即重新部署」生效。"
            )
        )
    )

    val TRANSFER_SELF_AND_SEND = EchoHelpSection(
        title = "本机节点与发送文件",
        subtitle = "小文件自动走剪贴板，大文件或多文件手动选设备发",
        illustrationRes = R.drawable.illus_echo_node_transfer,
        items = listOf(
            EchoHelpItem(
                title = "本机显示名称",
                detail = "给这台手机起个好认的名字（比如「随身手机」），其他电脑或手机选节点时会直接看到这个名字。"
            ),
            EchoHelpItem(
                title = "智能发送文件 / 图片",
                badge = "10 MB 分界",
                detail = "单个文件不大于 10 MB 且已配 SyncClipboard 时直接推到剪贴板；超过 10 MB 或一次选多个文件时，弹出同步网络设备列表由你挑一台再发。"
            ),
            EchoHelpItem(
                title = "按节点发送",
                detail = "无论文件多大，固定弹出设备列表手动选目标电脑、手机或公共中转目录。"
            ),
            EchoHelpItem(
                title = "系统分享入口",
                detail = "在相册、微信或文件管理器点「分享 → EchoIME 传文件」，不用先打开本应用就能直接发。"
            )
        )
    )

    val TRANSFER_SC = EchoHelpSection(
        title = "剪贴板自动同步区",
        subtitle = "仅自动处理 10 MB 以内内容，本地只留最新 1 条缓存",
        illustrationRes = R.drawable.illus_echo_clipboard_sync,
        items = listOf(
            EchoHelpItem(
                title = "10 MB 自动上限",
                badge = "静默跳过",
                detail = "其他设备复制了超过 10 MB 的文件时，本机自动轮询会静默跳过不耗流量，只在这里显示文件名和大小，你点一下才会按需下载。"
            ),
            EchoHelpItem(
                title = "最新 1 条缓存",
                detail = "收到新图片或文件时自动淘汰旧缓存，不建历史库、不占手机空间；点击可保存到相册/下载目录、用其他应用打开或清除。"
            ),
            EchoHelpItem(
                title = "键盘顶部一键发图",
                detail = "收到不大于 10 MB 的图片后，打字时键盘顶部建议条会出现「[图片]」芯片，点一下直接发进微信、QQ 或 Telegram 聊天框。"
            )
        )
    )

    val TRANSFER_NODES_AND_INBOX = EchoHelpSection(
        title = "同步网络节点与收件箱",
        subtitle = "自动发现同一同步网络内的手机与电脑，按设备收发",
        illustrationRes = R.drawable.illus_echo_node_transfer,
        items = listOf(
            EchoHelpItem(
                title = "自动发现设备节点",
                detail = "同时读取 EchoIME/桌面伴侣上报的在线节点和 WebDAV 根下已有的 Rime 同步电脑，点击任一设备即可挑文件直传。"
            ),
            EchoHelpItem(
                title = "发给本机 vs 公共中转",
                detail = "「[发给本机]」只存放专门发到这台设备收件箱的文件；「[公共中转]」所有接入同步网络的设备都能看到。"
            ),
            EchoHelpItem(
                title = "下载与清理",
                detail = "列表实时读取远端，点选文件可下载保存到相册/下载目录、转发，或直接从 WebDAV 删除腾空间。"
            )
        )
    )

    val KEYBOARD = EchoHelpSection(
        title = "虚拟键盘与手势",
        subtitle = "快捷滑动与底部栏布局说明",
        illustrationRes = R.drawable.illus_echo_keyboard_gestures,
        items = listOf(
            EchoHelpItem(
                title = "字母键双向滑动",
                badge = "默认开启",
                detail = "26 键字母上滑直接出大写字母，下滑直接出键帽上标注的数字或符号，减少切换面板。"
            ),
            EchoHelpItem(
                title = "底部栏快捷操作",
                detail = "左起「符」「123」「中/英」「空格」「，/。」「发送」；逗号键直按出逗号、上滑出句号、长按出常用标点。"
            ),
            EchoHelpItem(
                title = "键盘区左右滑移光标",
                badge = "默认开启",
                detail = "在键盘按键区单指左右滑动即可连续移动输入光标；自动避开退格键滑动删除、字母键上下滑与双手快速连打。"
            ),
            EchoHelpItem(
                title = "按住空格录音，松开转文字",
                badge = "内置语音",
                detail = "按住空格键即可开始录音，松开自动调用你配置的语音识别接口转成文字上屏；按住时手指上滑可取消本次录音。"
            ),
            EchoHelpItem(
                title = "键盘高度与反馈",
                detail = "可微调竖屏/横屏键盘高度、按键震动强度和按键音效。"
            )
        )
    )

    val CANDIDATES = EchoHelpSection(
        title = "候选词栏设置",
        subtitle = "控制打字时的候选词排布、字号与展开方式",
        illustrationRes = R.drawable.illus_echo_candidates_bar,
        items = listOf(
            EchoHelpItem(
                title = "候选词字号与间距",
                detail = "调大字号更易看清，调小可在单行里一次看到更多候选词。"
            ),
            EchoHelpItem(
                title = "展开候选网格",
                detail = "候选词较多时可点击右侧箭头展开多行网格，方便快速翻选生僻字词。"
            ),
            EchoHelpItem(
                title = "顶部常驻工具栏",
                detail = "未打字时显示表情、剪贴板、编辑光标、撤销和更多菜单，打字时自动切换为候选词栏。"
            )
        )
    )

    val CLIPBOARD = EchoHelpSection(
        title = "本地剪贴板设置",
        subtitle = "管理本机剪贴板监听、建议条与隐私保护",
        illustrationRes = R.drawable.illus_echo_clipboard_sync,
        items = listOf(
            EchoHelpItem(
                title = "剪贴板监听与建议条",
                detail = "开启后复制文字或图片会在键盘顶部短暂出现快捷芯片，点一下直接粘贴或发图。"
            ),
            EchoHelpItem(
                title = "敏感内容显示与同步",
                badge = "隐私",
                detail = "密码管理器或系统标记为敏感的复制内容在本机历史列表中默认遮挡显示，但会正常参与自建服务器跨设备剪贴板同步。"
            ),
            EchoHelpItem(
                title = "保留条数与时长",
                detail = "可设定本地剪贴板历史条数上限，避免过旧内容堆积。"
            )
        )
    )

    val THEME = EchoHelpSection(
        title = "主题与外观",
        subtitle = "内置 EchoLight / EchoDark 日夜配色，支持自定义",
        illustrationRes = R.drawable.illus_echo_theme_style,
        items = listOf(
            EchoHelpItem(
                title = "跟随系统日夜切换",
                badge = "推荐开启",
                detail = "白天自动用清爽浅灰底白键帽（EchoLight），夜间自动切深色护眼主题（EchoDark）。"
            ),
            EchoHelpItem(
                title = "圆角独立键帽与边框",
                detail = "在「配置」标签里可开关按键边框、调整键帽圆角与顶部工具栏显示样式。"
            ),
            EchoHelpItem(
                title = "自定义主题",
                detail = "点击「新建主题」可自由换背景图、改键帽与高亮配色。"
            )
        )
    )

    val SYMBOLS = EchoHelpSection(
        title = "表情与符号设置",
        subtitle = "定制符号分类、Emoji 与常用短语",
        illustrationRes = R.drawable.illus_echo_advanced_symbols,
        items = listOf(
            EchoHelpItem(
                title = "符号与表情面板",
                detail = "点击底部「符」键直达符号面板，长按「符」可快速切换 Emoji、颜文字或常用短语。"
            ),
            EchoHelpItem(
                title = "Emoji 显示与肤色",
                detail = "可调整默认 Emoji 肤色偏好，以及是否在候选词中显示对应表情。"
            )
        )
    )

    val ADVANCED = EchoHelpSection(
        title = "高级与数据管理",
        subtitle = "备份导出、恢复配置与排查问题",
        illustrationRes = R.drawable.illus_echo_advanced_symbols,
        items = listOf(
            EchoHelpItem(
                title = "导出 / 导入用户数据",
                detail = "可将整套配置和本地 Rime 词库打包导出备份，换机时一键导入恢复。"
            ),
            EchoHelpItem(
                title = "诊断与日志",
                detail = "遇到输入异常或同步报错时，可在此查看运行状态或导出日志定位原因。"
            )
        )
    )

    val GLOBAL_CONFIG = EchoHelpSection(
        title = "Fcitx 全局选项",
        subtitle = "底层引擎的通用行为与快捷键规则",
        illustrationRes = R.drawable.illus_echo_advanced_symbols,
        items = listOf(
            EchoHelpItem(
                title = "输入法切换与候选翻页",
                detail = "配置中英文切换策略、候选词每页个数及外接实体键盘的快捷键。"
            ),
            EchoHelpItem(
                title = "共享输入状态",
                detail = "决定切换应用时是否保持当前中英文状态，按个人习惯选择即可。"
            )
        )
    )

    val VOICE_ASR = EchoHelpSection(
        title = "语音识别接口（ASR）",
        subtitle = "按住空格键说话，松开自动转文字，全可配置不绑定厂商",
        illustrationRes = R.drawable.illus_echo_voice_ai,
        items = listOf(
            EchoHelpItem(
                title = "按住空格录音 / 上滑取消",
                badge = "快捷手势",
                detail = "在任意输入框按住空格键约 0.3 秒进入录音并弹出实时波形浮层，松开自动转文字上屏；按住时向上滑动手指再松开即可取消。"
            ),
            EchoHelpItem(
                title = "主 / 备 ASR 接口地址",
                badge = "OpenAI 兼容",
                detail = "填写兼容 /v1/audio/transcriptions 的地址（如自建 Whisper / FunASR 网关、Groq、硅基流动等），主地址故障自动切备用。"
            ),
            EchoHelpItem(
                title = "模型、语言与提示词",
                detail = "填入服务端支持的模型名（如 whisper-1、FunAudioLLM/SenseVoiceSmall），语言默认 zh；提示词可填常见人名或专业词提升识别率。"
            )
        )
    )

    val VOICE_LLM = EchoHelpSection(
        title = "大模型语音润色（LLM）",
        subtitle = "可选后处理：去除口癖与卡顿、补全标点，失败自动回退原句",
        illustrationRes = R.drawable.illus_echo_voice_ai,
        items = listOf(
            EchoHelpItem(
                title = "开启与回退保护",
                badge = "不丢字",
                detail = "默认关闭以追求最快出字；开启后会在语音转写完成时调用自配大模型顺句加标点，若接口超时或报错会自动上屏原始转写文本。"
            ),
            EchoHelpItem(
                title = "键盘内嵌 AI 助手",
                badge = "流式预览",
                detail = "点击快捷栏「AI」图标打开键盘内嵌面板，支持随手翻译、润色改语气、联动剪贴板按当前 App 说话习惯帮回与提炼、指令直出，并可在面板顶部直切在线大模型预设。"
            ),
            EchoHelpItem(
                title = "OpenAI 兼容接口与自定义指令",
                detail = "在「在线模型管理」配置任意 /v1/chat/completions 服务；此处可自定义语音润色提示词及 AI 助手的专属快捷指令。"
            )
        )
    )

    val SMART_PREDICTION = EchoHelpSection(
        title = "智能短句预测",
        subtitle = "本地四层即时预测 + 可选云端快模型异步补位，标点后也能续写",
        illustrationRes = R.drawable.illus_echo_voice_ai,
        items = listOf(
            EchoHelpItem(
                title = "个人历史短句学习",
                badge = "仅存本机",
                detail = "在应用私有数据库里记录常用分句与标点后衔接，越用越贴合你的口语习惯；密码框与隐私模式自动停记，可随时一键清空。"
            ),
            EchoHelpItem(
                title = "剪贴板与上下文联动",
                badge = "非敏感条目",
                detail = "当输入「地址：」「手机号」「链接」「验证码」等提示语时，自动从近 10 分钟内的非敏感剪贴板（含跨设备同步）里直推对应内容。"
            ),
            EchoHelpItem(
                title = "可选云端短句续写",
                badge = "默认关闭",
                detail = "开启后复用「在线模型管理」中配置的大模型接口（也可单独填一个更快的轻量模型），停顿后异步补出 3 至 4 条语境短句；发往云端前自动遮蔽长数字与邮箱，断网时自动退回本地。"
            )
        )
    )

    val ONLINE_MODELS = EchoHelpSection(
        title = "在线模型管理",
        subtitle = "集中配置在线语音（ASR）与大模型（LLM）端点，支持常用模板与自定义预设一键切换",
        illustrationRes = R.drawable.illus_echo_voice_ai,
        items = listOf(
            EchoHelpItem(
                title = "预设端点一键切换",
                badge = "多端点",
                detail = "内置常见 OpenAI 兼容公开模板，也可把你的自建网关、公司或个人端点保存为自定义预设，随时一键切换。"
            ),
            EchoHelpItem(
                title = "跨主机 API Key 隔离",
                badge = "防误发",
                detail = "套用不同服务商的公开模板时自动清空旧 API Key，避免把原服务商密钥误发到新地址；同一服务商内切换模型时自动保留密钥。"
            ),
            EchoHelpItem(
                title = "语音润色与短句续写共用 LLM",
                detail = "此处配置的在线大模型同时供语音顺句润色与云端短句续写使用，支持主备地址自动故障转移。"
            )
        )
    )

    val OFFLINE_MODELS = EchoHelpSection(
        title = "离线模型管理",
        subtitle = "按需下载端侧语音与拼音语法模型，卸载 App 时同步彻底清理",
        illustrationRes = R.drawable.illus_echo_voice_ai,
        items = listOf(
            EchoHelpItem(
                title = "端侧语音识别（ASR）",
                badge = "流式低延迟",
                detail = "基于 sherpa-onnx 在独立 :voice 子进程离线运行；按下录音自动预热，流式模型支持边说边算，闲置 5 分钟自动卸载释放内存。"
            ),
            EchoHelpItem(
                title = "万象拼音语法模型",
                badge = "零额外引擎",
                detail = "复用内置 Rime Octagram 引擎，安装后自动写入雾凇拼音配置并重新部署，大幅提升长句整句选词准确度。"
            ),
            EchoHelpItem(
                title = "私有存储与卸载同步删除",
                badge = "不留残留",
                detail = "所有模型保存在应用私有目录且排除在系统云备份之外；点删除立即释放空间，卸载 EchoIME 时系统自动清空全部模型。"
            )
        )
    )
}
