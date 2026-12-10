/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.view.Gravity
import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.appcompat.widget.SwitchCompat
import androidx.core.content.ContextCompat
import androidx.fragment.app.Fragment
import androidx.navigation.fragment.findNavController
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.InputFeedbacks.InputFeedbackMode
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.theme.ThemeManager
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointKind
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlinePresetStore
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import org.fcitx.fcitx5.android.utils.InputMethodUtil
import org.fcitx.fcitx5.android.utils.navigateWithAnim
import splitties.dimensions.dp

/**
 * EchoIME 手机端 4 步首次配置引导：
 * 安装后首次启动自动打开，且作为主设置页第一项随时可重新调起。
 */
class EchoOnboardingFragment : Fragment() {

    private var currentStep = 0
    private lateinit var stepTabsContainer: LinearLayout
    private lateinit var contentContainer: LinearLayout
    private lateinit var prevBtn: Button
    private lateinit var skipBtn: Button
    private lateinit var nextBtn: Button

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        currentStep = savedInstanceState?.getInt(KEY_STEP, 0) ?: 0
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putInt(KEY_STEP, currentStep)
    }

    override fun onCreateView(
        inflater: LayoutInflater,
        container: ViewGroup?,
        savedInstanceState: Bundle?
    ): View {
        val ctx = requireContext()
        val root = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(ContextCompat.getColor(ctx, R.color.echo_canvas))
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        }

        // 顶部步骤指示条
        stepTabsContainer = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(ctx.dp(14), ctx.dp(12), ctx.dp(14), ctx.dp(8))
        }
        root.addView(
            stepTabsContainer,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
        )

        // 中间可滚动步骤内容
        val scroll = ScrollView(ctx).apply {
            isFillViewport = true
        }
        contentContainer = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(ctx.dp(16), ctx.dp(8), ctx.dp(16), ctx.dp(20))
        }
        scroll.addView(
            contentContainer,
            ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            )
        )
        root.addView(
            scroll,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f
            )
        )

        // 底部固定操作栏
        val bottomBar = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(ContextCompat.getColor(ctx, R.color.echo_surface))
            setPadding(ctx.dp(16), ctx.dp(10), ctx.dp(16), ctx.dp(12))
        }

        prevBtn = makeSecondaryButton("上一步").apply {
            setOnClickListener {
                if (currentStep > 0) {
                    currentStep -= 1
                    renderStep()
                }
            }
        }
        skipBtn = makeSecondaryButton("跳过引导").apply {
            setOnClickListener { finishOnboarding() }
        }
        nextBtn = makePrimaryButton("下一步").apply {
            setOnClickListener {
                if (currentStep < TOTAL_STEPS - 1) {
                    currentStep += 1
                    renderStep()
                } else {
                    finishOnboarding()
                }
            }
        }

        bottomBar.addView(prevBtn)
        bottomBar.addView(
            View(ctx),
            LinearLayout.LayoutParams(0, 1, 1f)
        )
        bottomBar.addView(
            skipBtn,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            ).apply { marginEnd = ctx.dp(8) }
        )
        bottomBar.addView(nextBtn)

        root.addView(
            bottomBar,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
        )

        renderStep()
        return root
    }

    override fun onResume() {
        super.onResume()
        if (::contentContainer.isInitialized) {
            renderStep()
        }
    }

    private fun finishOnboarding() {
        AppPrefs.getInstance().internal.onboardingCompleted.setValue(true)
        if (!findNavController().popBackStack()) {
            findNavController().navigateWithAnim(SettingsRoute.Index)
        }
    }

    private fun renderStep() {
        renderStepTabs()
        contentContainer.removeAllViews()
        when (currentStep) {
            0 -> renderStepEnableIme()
            1 -> renderStepAppearance()
            2 -> renderStepVoiceAi()
            else -> renderStepSync()
        }
        prevBtn.visibility = if (currentStep == 0) View.GONE else View.VISIBLE
        nextBtn.text = if (currentStep == TOTAL_STEPS - 1) "完成配置" else "下一步"
    }

    private fun renderStepTabs() {
        val ctx = requireContext()
        stepTabsContainer.removeAllViews()
        val labels = listOf("1. 启用", "2. 外观", "3. 语音AI", "4. 云同步")
        val brand = ContextCompat.getColor(ctx, R.color.echo_brand)
        val brandSoft = ContextCompat.getColor(ctx, R.color.echo_brand_soft)
        val brandOnSoft = ContextCompat.getColor(ctx, R.color.echo_brand_on_soft)
        val surface = ContextCompat.getColor(ctx, R.color.echo_surface)
        val textSec = ContextCompat.getColor(ctx, R.color.echo_text_secondary)

        labels.forEachIndexed { idx, label ->
            val active = idx == currentStep
            val pill = TextView(ctx).apply {
                text = label
                textSize = 12.5f
                gravity = Gravity.CENTER
                setTypeface(null, if (active) Typeface.BOLD else Typeface.NORMAL)
                setTextColor(if (active) brandOnSoft else textSec)
                setPadding(ctx.dp(6), ctx.dp(8), ctx.dp(6), ctx.dp(8))
                background = GradientDrawable().apply {
                    cornerRadius = ctx.dp(10f)
                    setColor(if (active) brandSoft else surface)
                    if (active) {
                        setStroke(ctx.dp(1), brand)
                    }
                }
                setOnClickListener {
                    currentStep = idx
                    renderStep()
                }
            }
            stepTabsContainer.addView(
                pill,
                LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                    marginStart = if (idx == 0) 0 else ctx.dp(6)
                }
            )
        }
    }

    private fun renderStepEnableIme() {
        val ctx = requireContext()
        val enabled = InputMethodUtil.isEnabled()
        val selected = InputMethodUtil.isSelected()

        val card = makeCard()
        card.addView(makeTitle("第 1 步 · 启用并切换回响输入法"))
        card.addView(makeBody("首次使用需要先在系统设置中开启回响输入法，再将其设为当前默认键盘。"))

        card.addView(
            makeStatusRow(
                "1. 在系统输入法列表中启用",
                if (enabled) "已启用" else "未启用",
                enabled
            )
        )
        if (!enabled) {
            card.addView(
                makePrimaryButton("前往系统设置启用").apply {
                    setOnClickListener { InputMethodUtil.startSettingsActivity(ctx) }
                },
                marginTopParams(8)
            )
        }

        card.addView(
            makeStatusRow(
                "2. 选择回响输入法为当前键盘",
                if (selected) "已选中" else "未选中",
                selected
            ),
            marginTopParams(14)
        )
        if (!selected) {
            card.addView(
                makePrimaryButton("切换为当前输入法").apply {
                    setOnClickListener { InputMethodUtil.showPicker() }
                },
                marginTopParams(8)
            )
        }

        if (enabled && selected) {
            card.addView(
                makeBody("系统输入法已就绪，可以点击下方「下一步」继续调整外观与语音功能。"),
                marginTopParams(12)
            )
        }
        contentContainer.addView(card)
    }

    private fun renderStepAppearance() {
        val ctx = requireContext()
        val themePrefs = ThemeManager.prefs
        val kbPrefs = AppPrefs.getInstance().keyboard
        val themeSummary = if (themePrefs.followSystemDayNightTheme.getValue()) {
            "跟随系统（${themePrefs.lightModeTheme.getValue().name} / ${themePrefs.darkModeTheme.getValue().name}）"
        } else {
            "固定主题（${themePrefs.normalModeTheme.getValue().name}）"
        }

        val card = makeCard()
        card.addView(makeTitle("第 2 步 · 键盘外观与输入手感"))
        card.addView(makeBody("当前主题：$themeSummary"))

        card.addView(
            makeSwitchRow(
                "跟随系统深浅色自动切换主题",
                themePrefs.followSystemDayNightTheme.getValue()
            ) { checked ->
                themePrefs.followSystemDayNightTheme.setValue(checked)
                renderStep()
            },
            marginTopParams(10)
        )
        card.addView(
            makeSwitchRow(
                "按键时开启触觉振动反馈",
                kbPrefs.hapticOnKeyPress.getValue() != InputFeedbackMode.Disabled
            ) { checked ->
                kbPrefs.hapticOnKeyPress.setValue(
                    if (checked) InputFeedbackMode.FollowingSystem else InputFeedbackMode.Disabled
                )
            },
            marginTopParams(6)
        )
        card.addView(
            makeSwitchRow(
                "默认展开键盘顶部快捷工具栏",
                kbPrefs.expandToolbarByDefault.getValue()
            ) { checked ->
                kbPrefs.expandToolbarByDefault.setValue(checked)
            },
            marginTopParams(6)
        )

        val btnRow = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
        }
        btnRow.addView(
            makeSecondaryButton("选择键盘主题").apply {
                setOnClickListener { navigateWithAnim(SettingsRoute.Theme) }
            },
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            ).apply { marginEnd = ctx.dp(8) }
        )
        btnRow.addView(
            makeSecondaryButton("调整键盘布局").apply {
                setOnClickListener { navigateWithAnim(SettingsRoute.VirtualKeyboard) }
            }
        )
        card.addView(btnRow, marginTopParams(14))
        contentContainer.addView(card)
    }

    private fun renderStepVoiceAi() {
        val ctx = requireContext()
        val voicePrefs = AppPrefs.getInstance().echoVoice
        val isOffline = voicePrefs.asrEngineMode.getValue() == "offline"
        val asrDesc = org.fcitx.fcitx5.android.echoime.ai.EchoConfiguredModelStore
            .describeSelection(voicePrefs, org.fcitx.fcitx5.android.echoime.ai.EchoModelUsage.ASR)
        val llmDesc = org.fcitx.fcitx5.android.echoime.ai.EchoConfiguredModelStore
            .describeSelection(voicePrefs, org.fcitx.fcitx5.android.echoime.ai.EchoModelUsage.LLM)
        val grammarOn = voicePrefs.offlineRimeGrammarId.getValue().isNotBlank()
        val offlineAsrOn = voicePrefs.offlineAsrModelId.getValue().isNotBlank()

        val card = makeCard()
        card.addView(makeTitle("第 3 步 · 语音输入、离线模型与 AI 助手（可选）"))
        card.addView(
            makeBody(
                "语音端点：$asrDesc\n" +
                    "大模型端点：$llmDesc\n" +
                    "离线模型：万象语法${if (grammarOn) "已启用" else "未启用"} · 离线语音${if (offlineAsrOn) "已选择" else "未选择"}"
            )
        )

        card.addView(
            makeSwitchRow("优先使用离线端侧语音识别", isOffline) { checked ->
                voicePrefs.asrEngineMode.setValue(if (checked) "offline" else "online")
                renderStep()
            },
            marginTopParams(10)
        )
        card.addView(
            makeSwitchRow(
                "语音识别后自动使用 AI 润色",
                voicePrefs.llmPostProcessEnabled.getValue()
            ) { checked ->
                voicePrefs.llmPostProcessEnabled.setValue(checked)
            },
            marginTopParams(6)
        )

        card.addView(
            makeSecondaryButton("配置在线语音与大模型 API").apply {
                setOnClickListener { navigateWithAnim(SettingsRoute.EchoOnlineModels) }
            },
            marginTopParams(12)
        )
        card.addView(
            makeSecondaryButton("下载离线语音与万象语法模型").apply {
                setOnClickListener { navigateWithAnim(SettingsRoute.EchoOfflineModels) }
            },
            marginTopParams(8)
        )
        card.addView(
            makeSecondaryButton("进入语音与 AI 详细设置").apply {
                setOnClickListener { navigateWithAnim(SettingsRoute.EchoVoice) }
            },
            marginTopParams(8)
        )
        contentContainer.addView(card)
    }

    private fun renderStepSync() {
        val syncPrefs = AppPrefs.getInstance().echoSync
        val serverConfigured = syncPrefs.serverPrimaryUrl.getValue().isNotBlank() ||
            syncPrefs.scPrimaryUrl.getValue().isNotBlank() ||
            syncPrefs.rimePrimaryUrl.getValue().isNotBlank()
        val scOn = syncPrefs.scEnabled.getValue()
        val rimeOn = syncPrefs.rimeSyncEnabled.getValue()

        val card = makeCard()
        card.addView(makeTitle("第 4 步 · 跨端剪贴板与词库同步（可选）"))
        card.addView(
            makeBody(
                "不配置服务器也能完整使用本地拼音、语音和剪贴板历史。" +
                    "如果需要与电脑端同步剪贴板、Rime 词库和互传文件，可前往填写服务器地址。"
            )
        )

        card.addView(
            makeStatusRow(
                "同步服务器",
                if (serverConfigured) "已填写" else "未配置",
                serverConfigured
            ),
            marginTopParams(10)
        )
        card.addView(
            makeStatusRow(
                "剪贴板同步",
                if (scOn) "已开启" else "未开启",
                scOn
            ),
            marginTopParams(8)
        )
        card.addView(
            makeStatusRow(
                "Rime 词库同步",
                if (rimeOn) "已开启" else "未开启",
                rimeOn
            ),
            marginTopParams(8)
        )

        card.addView(
            makeSecondaryButton("前往配置跨端云同步").apply {
                setOnClickListener { navigateWithAnim(SettingsRoute.EchoSync) }
            },
            marginTopParams(14)
        )
        contentContainer.addView(card)
    }

    private fun makeCard(): LinearLayout {
        val ctx = requireContext()
        return LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(ctx.dp(18), ctx.dp(18), ctx.dp(18), ctx.dp(18))
            background = GradientDrawable().apply {
                cornerRadius = ctx.dp(14f)
                setColor(ContextCompat.getColor(ctx, R.color.echo_surface))
                setStroke(ctx.dp(1), ContextCompat.getColor(ctx, R.color.echo_border))
            }
        }
    }

    private fun makeTitle(text: String): TextView {
        val ctx = requireContext()
        return TextView(ctx).apply {
            this.text = text
            textSize = 17f
            setTypeface(null, Typeface.BOLD)
            setTextColor(ContextCompat.getColor(ctx, R.color.echo_text_primary))
        }
    }

    private fun makeBody(text: String): TextView {
        val ctx = requireContext()
        return TextView(ctx).apply {
            this.text = text
            textSize = 13.5f
            setLineSpacing(ctx.dp(3).toFloat(), 1f)
            setTextColor(ContextCompat.getColor(ctx, R.color.echo_text_secondary))
            setPadding(0, ctx.dp(8), 0, 0)
        }
    }

    private fun makeStatusRow(label: String, status: String, ok: Boolean): LinearLayout {
        val ctx = requireContext()
        val row = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(ctx.dp(12), ctx.dp(10), ctx.dp(12), ctx.dp(10))
            background = GradientDrawable().apply {
                cornerRadius = ctx.dp(10f)
                setColor(ContextCompat.getColor(ctx, R.color.echo_surface_subtle))
            }
        }
        row.addView(
            TextView(ctx).apply {
                text = label
                textSize = 14f
                setTextColor(ContextCompat.getColor(ctx, R.color.echo_text_primary))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        )
        row.addView(
            TextView(ctx).apply {
                text = status
                textSize = 12.5f
                setTypeface(null, Typeface.BOLD)
                setTextColor(
                    if (ok) 0xFF16A34A.toInt()
                    else ContextCompat.getColor(ctx, R.color.echo_text_secondary)
                )
            }
        )
        return row
    }

    private fun makeSwitchRow(
        label: String,
        initial: Boolean,
        onChanged: (Boolean) -> Unit
    ): LinearLayout {
        val ctx = requireContext()
        val row = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(ctx.dp(4), ctx.dp(6), ctx.dp(4), ctx.dp(6))
        }
        row.addView(
            TextView(ctx).apply {
                text = label
                textSize = 14f
                setTextColor(ContextCompat.getColor(ctx, R.color.echo_text_primary))
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        )
        row.addView(
            SwitchCompat(ctx).apply {
                isChecked = initial
                setOnCheckedChangeListener { _, checked -> onChanged(checked) }
            }
        )
        return row
    }

    private fun makePrimaryButton(label: String): Button {
        val ctx = requireContext()
        return Button(ctx).apply {
            text = label
            isAllCaps = false
            textSize = 14f
            setTextColor(0xFFFFFFFF.toInt())
            setPadding(ctx.dp(16), ctx.dp(8), ctx.dp(16), ctx.dp(8))
            background = GradientDrawable().apply {
                cornerRadius = ctx.dp(10f)
                setColor(ContextCompat.getColor(ctx, R.color.echo_brand))
            }
        }
    }

    private fun makeSecondaryButton(label: String): Button {
        val ctx = requireContext()
        return Button(ctx).apply {
            text = label
            isAllCaps = false
            textSize = 13.5f
            setTextColor(ContextCompat.getColor(ctx, R.color.echo_brand_on_soft))
            setPadding(ctx.dp(14), ctx.dp(8), ctx.dp(14), ctx.dp(8))
            background = GradientDrawable().apply {
                cornerRadius = ctx.dp(10f)
                setColor(ContextCompat.getColor(ctx, R.color.echo_brand_soft))
            }
        }
    }

    private fun marginTopParams(topDp: Int): LinearLayout.LayoutParams {
        return LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { topMargin = requireContext().dp(topDp) }
    }

    companion object {
        private const val KEY_STEP = "echo_onboarding_step"
        private const val TOTAL_STEPS = 4
    }
}
