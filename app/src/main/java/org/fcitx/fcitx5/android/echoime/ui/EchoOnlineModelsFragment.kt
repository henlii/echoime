/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.os.Bundle
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.ScrollView
import android.widget.TextView
import androidx.appcompat.app.AlertDialog
import androidx.lifecycle.lifecycleScope
import androidx.preference.Preference
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrClient
import org.fcitx.fcitx5.android.echoime.ai.EchoLlmClient
import org.fcitx.fcitx5.android.echoime.ai.EchoModelProvider
import org.fcitx.fcitx5.android.echoime.ai.EchoModelProviderCatalog
import org.fcitx.fcitx5.android.echoime.ai.EchoModelProviderStore
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.utils.toast
import splitties.dimensions.dp

/**
 * EchoIME 模型与服务商（Provider）独立配置页：
 * 与桌面端统一对齐，内置 11 家常用 OpenAI 兼容服务商，支持自定义 Provider、
 * 独立保存各自 API Key、一键设为默认 LLM / ASR 与连通性测试。
 */
class EchoOnlineModelsFragment : PaddingPreferenceFragment() {

    private val voicePrefs get() = AppPrefs.getInstance().echoVoice

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        rebuildScreen()
    }

    override fun onResume() {
        super.onResume()
        if (isAdded) rebuildScreen()
    }

    private fun rebuildScreen() {
        val ctx = context ?: return
        val providers = EchoModelProviderStore.loadAll(voicePrefs)
        val activeLlmId = voicePrefs.activeLlmProviderId.getValue()
        val activeAsrId = voicePrefs.activeAsrProviderId.getValue()

        preferenceScreen = preferenceManager.createPreferenceScreen(ctx).apply {
            addHelpCategory(R.string.echo_online_models, EchoHelpCatalog.ONLINE_MODELS) {
                addPreference(
                    Preference(ctx).apply {
                        isIconSpaceReserved = false
                        isSingleLineTitle = false
                        title = "默认大模型（LLM）"
                        summary = EchoModelProviderStore.describeActiveLlm(voicePrefs)
                        setOnPreferenceClickListener {
                            showQuickTestOrSwitch(isAsr = false, providers = providers)
                            true
                        }
                    }
                )
                addPreference(
                    Preference(ctx).apply {
                        isIconSpaceReserved = false
                        isSingleLineTitle = false
                        title = "默认语音识别（ASR）"
                        summary = EchoModelProviderStore.describeActiveAsr(voicePrefs)
                        setOnPreferenceClickListener {
                            showQuickTestOrSwitch(isAsr = true, providers = providers)
                            true
                        }
                    }
                )
            }

            addHelpCategory(R.string.echo_voice_asr_category, EchoHelpCatalog.VOICE_LLM) {
                title = "模型服务商（Providers）"
                addPreference(
                    Preference(ctx).apply {
                        isIconSpaceReserved = false
                        title = "+ 添加自定义 Provider"
                        summary = "任意 OpenAI 兼容中转站、OneAPI、vLLM 或私有网关"
                        setOnPreferenceClickListener {
                            showProviderEditor(existing = null)
                            true
                        }
                    }
                )

                for (p in providers) {
                    val tags = buildList {
                        if (p.id == activeLlmId) add("默认 LLM")
                        if (p.id == activeAsrId) add("默认语音")
                        if (p.apiKey.isNotBlank()) add("已配 Key")
                        if (p.supportsAsr) add("支持语音")
                        if (!p.builtIn) add("自定义")
                    }
                    val tagLine = if (tags.isNotEmpty()) "${tags.joinToString(" · ")}\n" else ""
                    addPreference(
                        Preference(ctx).apply {
                            isIconSpaceReserved = false
                            isSingleLineTitle = false
                            title = p.name
                            summary = "$tagLine${p.baseUrl}"
                            setOnPreferenceClickListener {
                                showProviderEditor(existing = p)
                                true
                            }
                        }
                    )
                }
            }
        }
    }

    private fun showQuickTestOrSwitch(isAsr: Boolean, providers: List<EchoModelProvider>) {
        val ctx = context ?: return
        val items = arrayOf(
            if (isAsr) "测试当前语音接口连通性" else "测试当前大模型接口连通性",
            "从服务商列表快速切换"
        )
        AlertDialog.Builder(ctx)
            .setTitle(if (isAsr) "当前语音识别（ASR）" else "当前大模型（LLM）")
            .setItems(items) { _, which ->
                if (which == 0) {
                    runConnectivityTest(
                        baseUrl = if (isAsr) voicePrefs.asrPrimaryUrl.getValue() else voicePrefs.llmPrimaryUrl.getValue(),
                        backupUrl = if (isAsr) voicePrefs.asrBackupUrl.getValue() else voicePrefs.llmBackupUrl.getValue(),
                        apiKey = if (isAsr) voicePrefs.asrApiKey.getValue() else voicePrefs.llmApiKey.getValue(),
                        timeoutSec = if (isAsr) voicePrefs.asrTimeoutSec.getValue() else voicePrefs.llmTimeoutSec.getValue(),
                        isAsr = isAsr
                    )
                } else {
                    val candidates = if (isAsr) providers.filter { it.supportsAsr } else providers
                    val labels = candidates.map {
                        val mark = if (it.apiKey.isNotBlank()) "（已配 Key）" else ""
                        "${it.name}$mark"
                    }.toTypedArray()
                    AlertDialog.Builder(ctx)
                        .setTitle(if (isAsr) "选择语音服务商" else "选择大模型服务商")
                        .setItems(labels) { _, idx ->
                            showProviderEditor(existing = candidates[idx])
                        }
                        .setNegativeButton(android.R.string.cancel, null)
                        .show()
                }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun showProviderEditor(existing: EchoModelProvider?) {
        val ctx = context ?: return
        val isNew = existing == null
        val activeLlmId = voicePrefs.activeLlmProviderId.getValue()
        val activeAsrId = voicePrefs.activeAsrProviderId.getValue()

        val root = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(ctx.dp(20), ctx.dp(12), ctx.dp(20), ctx.dp(8))
        }

        fun addLabel(text: String) {
            root.addView(
                TextView(ctx).apply {
                    this.text = text
                    textSize = 12.5f
                    setPadding(0, ctx.dp(8), 0, ctx.dp(2))
                }
            )
        }

        val nameInput = EditText(ctx).apply {
            hint = "例如：我的 OneAPI / 公司网关"
            setText(existing?.name.orEmpty())
            isSingleLine = true
        }
        if (isNew || !existing!!.builtIn) {
            addLabel("服务商名称")
            root.addView(nameInput)
        }

        addLabel("API 接口地址（Base URL）")
        val baseUrlInput = EditText(ctx).apply {
            hint = "https://api.example.com/v1"
            setText(existing?.baseUrl.orEmpty())
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            isSingleLine = true
        }
        root.addView(baseUrlInput)

        addLabel("API Key")
        val hasSavedKey = existing?.apiKey?.isNotBlank() == true
        val apiKeyInput = EditText(ctx).apply {
            hint = if (hasSavedKey) {
                "已保存（${EchoModelProviderCatalog.maskApiKey(existing!!.apiKey)}），留空保持不变"
            } else {
                "输入 API Key（本地 Ollama 可留空）"
            }
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            isSingleLine = true
        }
        root.addView(apiKeyInput)

        val clearKeyCheck = CheckBox(ctx).apply {
            text = "清除已保存的 API Key"
            visibility = if (hasSavedKey) View.VISIBLE else View.GONE
        }
        root.addView(clearKeyCheck)

        val backupUrlInput = EditText(ctx).apply {
            hint = "留空不启用主备切换"
            setText(existing?.backupUrl.orEmpty())
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            isSingleLine = true
        }

        var cachedRemoteModels: List<String>? = null
        var cachedFetchSig = ""

        fun resolveCurrentEndpoint(): Triple<String, String, String>? {
            val url = baseUrlInput.text.toString().trim()
            if (url.isEmpty()) {
                ctx.toast("请先填写 API 接口地址")
                return null
            }
            val finalKey = when {
                clearKeyCheck.isChecked -> ""
                apiKeyInput.text.toString().trim().isNotEmpty() -> apiKeyInput.text.toString().trim()
                else -> existing?.apiKey.orEmpty()
            }
            return Triple(url, backupUrlInput.text.toString().trim(), finalKey)
        }

        fun openRemoteModelPicker(
            models: List<String>,
            isAsr: Boolean,
            targetInput: EditText,
            onRefresh: () -> Unit
        ) {
            val pickerRoot = LinearLayout(ctx).apply {
                orientation = LinearLayout.VERTICAL
                setPadding(ctx.dp(16), ctx.dp(10), ctx.dp(16), ctx.dp(4))
            }
            val searchInput = EditText(ctx).apply {
                hint = if (isAsr) "搜索语音模型名，如 whisper / sensevoice…" else "搜索模型名，如 qwen / deepseek / gpt…"
                isSingleLine = true
            }
            pickerRoot.addView(searchInput)

            val audioCount = models.count { EchoLlmClient.isLikelyAsrModel(it) }
            val onlyAsrCheck = CheckBox(ctx).apply {
                text = "仅看语音模型（$audioCount / ${models.size}）"
                isChecked = isAsr && audioCount > 0
                visibility = if (isAsr && audioCount > 0) View.VISIBLE else View.GONE
            }
            pickerRoot.addView(onlyAsrCheck)

            val countLabel = TextView(ctx).apply {
                textSize = 12f
                setPadding(0, ctx.dp(4), 0, ctx.dp(4))
            }
            pickerRoot.addView(countLabel)

            val displayed = ArrayList<String>()
            val adapter = ArrayAdapter(ctx, android.R.layout.simple_list_item_1, displayed)
            val listView = ListView(ctx).apply {
                this.adapter = adapter
            }
            pickerRoot.addView(
                listView,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    ctx.dp(320)
                )
            )

            fun applyFilter() {
                val q = searchInput.text.toString().trim().lowercase()
                val base = if (onlyAsrCheck.visibility == View.VISIBLE && onlyAsrCheck.isChecked) {
                    models.filter { EchoLlmClient.isLikelyAsrModel(it) }
                } else {
                    models
                }
                val filtered = if (q.isEmpty()) base else base.filter { it.lowercase().contains(q) }
                displayed.clear()
                displayed.addAll(filtered)
                adapter.notifyDataSetChanged()
                countLabel.text = "共 ${models.size} 个模型，当前匹配 ${filtered.size} 个"
            }

            applyFilter()
            searchInput.addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
                override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) = applyFilter()
                override fun afterTextChanged(s: Editable?) = Unit
            })
            onlyAsrCheck.setOnCheckedChangeListener { _, _ -> applyFilter() }

            lateinit var pickerDialog: AlertDialog
            listView.setOnItemClickListener { _, _, position, _ ->
                val chosen = displayed.getOrNull(position) ?: return@setOnItemClickListener
                targetInput.setText(chosen)
                pickerDialog.dismiss()
            }

            pickerDialog = AlertDialog.Builder(ctx)
                .setTitle(if (isAsr) "选择语音模型（ASR）" else "选择大模型（LLM）")
                .setView(pickerRoot)
                .setNeutralButton("刷新列表") { _, _ -> onRefresh() }
                .setNegativeButton(android.R.string.cancel, null)
                .create()
            pickerDialog.show()
        }

        fun triggerFetchModels(triggerBtn: Button, isAsr: Boolean, targetInput: EditText, forceRefresh: Boolean = false) {
            val (url, backup, key) = resolveCurrentEndpoint() ?: return
            val sig = "$url|$backup|${key.hashCode()}"
            val cached = cachedRemoteModels
            if (!forceRefresh && cached != null && cachedFetchSig == sig) {
                openRemoteModelPicker(cached, isAsr, targetInput) {
                    triggerFetchModels(triggerBtn, isAsr, targetInput, forceRefresh = true)
                }
                return
            }
            val originText = triggerBtn.text
            triggerBtn.isEnabled = false
            triggerBtn.text = "拉取中…"
            viewLifecycleOwner.lifecycleScope.launch {
                val res = withContext(Dispatchers.IO) {
                    EchoLlmClient(
                        primaryUrl = url,
                        backupUrl = backup,
                        apiKey = key,
                        timeoutSec = existing?.timeoutSec ?: 20
                    ).fetchModels()
                }
                val liveCtx = this@EchoOnlineModelsFragment.context ?: return@launch
                triggerBtn.isEnabled = true
                triggerBtn.text = originText
                res.onSuccess { list ->
                    cachedRemoteModels = list
                    cachedFetchSig = sig
                    liveCtx.toast("已获取 ${list.size} 个模型")
                    openRemoteModelPicker(list, isAsr, targetInput) {
                        triggerFetchModels(triggerBtn, isAsr, targetInput, forceRefresh = true)
                    }
                }.onFailure { err ->
                    liveCtx.toast("获取模型列表失败：${err.message ?: "网络异常"}")
                }
            }
        }

        val llmModelInput = EditText(ctx).apply {
            hint = "输入模型名或点击下方推荐"
            val initModel = if (existing != null && existing.id == activeLlmId && voicePrefs.llmModel.getValue().isNotBlank()) {
                voicePrefs.llmModel.getValue()
            } else {
                existing?.llmModels?.firstOrNull().orEmpty()
            }
            setText(initModel)
            isSingleLine = true
        }
        val llmHeaderRow = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, ctx.dp(8), 0, ctx.dp(2))
            addView(
                TextView(ctx).apply {
                    text = "大模型（LLM）模型名"
                    textSize = 12.5f
                },
                LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            )
            addView(
                Button(ctx).apply {
                    text = "获取模型"
                    textSize = 11.5f
                    isAllCaps = false
                    setOnClickListener { triggerFetchModels(this, isAsr = false, targetInput = llmModelInput) }
                },
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                )
            )
        }
        root.addView(llmHeaderRow)
        root.addView(llmModelInput)

        if (!existing?.llmModels.isNullOrEmpty()) {
            root.addView(buildModelChipsRow(existing!!.llmModels) { llmModelInput.setText(it) })
        }

        val supportsAsrCheck = CheckBox(ctx).apply {
            text = "此服务商支持在线语音识别（ASR）"
            isChecked = existing?.supportsAsr ?: false
        }
        root.addView(supportsAsrCheck)

        val asrSection = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            visibility = if (supportsAsrCheck.isChecked) View.VISIBLE else View.GONE
        }
        supportsAsrCheck.setOnCheckedChangeListener { _, checked ->
            asrSection.visibility = if (checked) View.VISIBLE else View.GONE
        }

        val asrModelInput = EditText(ctx).apply {
            hint = "语音模型名（如 whisper-1）"
            val initAsr = if (existing != null && existing.id == activeAsrId && voicePrefs.asrModel.getValue().isNotBlank()) {
                voicePrefs.asrModel.getValue()
            } else {
                existing?.asrModels?.firstOrNull().orEmpty()
            }
            setText(initAsr)
            isSingleLine = true
        }
        val asrHeaderRow = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, ctx.dp(6), 0, ctx.dp(2))
            addView(
                TextView(ctx).apply {
                    text = "语音识别（ASR）模型名"
                    textSize = 12.5f
                },
                LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            )
            addView(
                Button(ctx).apply {
                    text = "获取模型"
                    textSize = 11.5f
                    isAllCaps = false
                    setOnClickListener { triggerFetchModels(this, isAsr = true, targetInput = asrModelInput) }
                },
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                )
            )
        }
        asrSection.addView(asrHeaderRow)
        asrSection.addView(asrModelInput)
        if (!existing?.asrModels.isNullOrEmpty()) {
            asrSection.addView(buildModelChipsRow(existing!!.asrModels) { asrModelInput.setText(it) })
        }
        val langInput = EditText(ctx).apply {
            hint = "语言（默认 zh）"
            setText(existing?.language?.ifBlank { "zh" } ?: "zh")
            isSingleLine = true
        }
        asrSection.addView(langInput)
        root.addView(asrSection)

        addLabel("备用 Base URL（可选）")
        root.addView(backupUrlInput)

        fun collectProvider(): EchoModelProvider? {
            val url = baseUrlInput.text.toString().trim()
            if (url.isEmpty()) {
                ctx.toast("请填写 API 接口地址")
                return null
            }
            val finalKey = when {
                clearKeyCheck.isChecked -> ""
                apiKeyInput.text.toString().trim().isNotEmpty() -> apiKeyInput.text.toString().trim()
                else -> existing?.apiKey.orEmpty()
            }
            val llmM = llmModelInput.text.toString().trim()
            val asrM = asrModelInput.text.toString().trim()
            val llmList = buildList {
                if (llmM.isNotEmpty()) add(llmM)
                existing?.llmModels?.forEach { if (it != llmM) add(it) }
            }
            val asrList = buildList {
                if (asrM.isNotEmpty()) add(asrM)
                existing?.asrModels?.forEach { if (it != asrM) add(it) }
            }
            return EchoModelProvider(
                id = existing?.id.orEmpty(),
                name = if (isNew || !existing!!.builtIn) {
                    nameInput.text.toString().trim().ifEmpty { "自定义服务商" }
                } else {
                    existing.name
                },
                baseUrl = url,
                backupUrl = backupUrlInput.text.toString().trim(),
                apiKey = finalKey,
                llmModels = llmList,
                asrModels = asrList,
                supportsLlm = true,
                supportsAsr = supportsAsrCheck.isChecked,
                language = langInput.text.toString().trim().ifEmpty { "zh" },
                timeoutSec = existing?.timeoutSec ?: 20,
                builtIn = existing?.builtIn ?: false,
                note = existing?.note.orEmpty()
            )
        }

        // 快捷操作按钮行：设为默认 LLM / 设为默认语音 / 测试连通
        val actionsRow = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, ctx.dp(10), 0, ctx.dp(4))
        }
        lateinit var dialog: AlertDialog

        actionsRow.addView(
            Button(ctx).apply {
                text = "设为默认LLM"
                textSize = 12f
                setOnClickListener {
                    val p = collectProvider() ?: return@setOnClickListener
                    EchoModelProviderStore.activateAsLlm(voicePrefs, p, llmModelInput.text.toString())
                    ctx.toast("已设为默认大模型：${p.name}")
                    dialog.dismiss()
                    rebuildScreen()
                }
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        )
        actionsRow.addView(
            Button(ctx).apply {
                text = "设为默认语音"
                textSize = 12f
                setOnClickListener {
                    val p = collectProvider() ?: return@setOnClickListener
                    EchoModelProviderStore.activateAsAsr(
                        voicePrefs,
                        p,
                        asrModelInput.text.toString(),
                        langInput.text.toString()
                    )
                    ctx.toast("已设为默认在线语音：${p.name}")
                    dialog.dismiss()
                    rebuildScreen()
                }
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        )
        actionsRow.addView(
            Button(ctx).apply {
                text = "测连通"
                textSize = 12f
                setOnClickListener {
                    val p = collectProvider() ?: return@setOnClickListener
                    runConnectivityTest(
                        baseUrl = p.baseUrl,
                        backupUrl = p.backupUrl,
                        apiKey = p.apiKey,
                        timeoutSec = p.timeoutSec,
                        isAsr = false
                    )
                }
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 0.8f)
        )
        root.addView(actionsRow)

        val scroll = ScrollView(ctx).apply { addView(root) }
        val builder = AlertDialog.Builder(ctx)
            .setTitle(existing?.name ?: "添加自定义 Provider")
            .setView(scroll)
            .setPositiveButton("保存", null)
            .setNegativeButton(android.R.string.cancel, null)

        if (!isNew) {
            builder.setNeutralButton(if (existing!!.builtIn) "恢复默认" else "删除") { _, _ ->
                EchoModelProviderStore.deleteOrResetProvider(voicePrefs, existing.id)
                ctx.toast(if (existing.builtIn) "已恢复默认模板" else "已删除自定义 Provider")
                rebuildScreen()
            }
        }

        dialog = builder.create()
        dialog.setOnShowListener {
            dialog.getButton(AlertDialog.BUTTON_POSITIVE)?.setOnClickListener {
                val p = collectProvider() ?: return@setOnClickListener
                EchoModelProviderStore.upsertProvider(voicePrefs, p)
                ctx.toast("已保存服务商配置")
                dialog.dismiss()
                rebuildScreen()
            }
        }
        dialog.show()
    }

    private fun buildModelChipsRow(models: List<String>, onPick: (String) -> Unit): View {
        val ctx = requireContext()
        val row = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, ctx.dp(4), 0, ctx.dp(4))
        }
        for (m in models) {
            row.addView(
                Button(ctx).apply {
                    text = m
                    textSize = 11.5f
                    isAllCaps = false
                    setOnClickListener { onPick(m) }
                },
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply { marginEnd = ctx.dp(6) }
            )
        }
        return HorizontalScrollView(ctx).apply {
            isHorizontalScrollBarEnabled = false
            addView(row)
        }
    }

    private fun runConnectivityTest(
        baseUrl: String,
        backupUrl: String,
        apiKey: String,
        timeoutSec: Int,
        isAsr: Boolean
    ) {
        val appCtx = context ?: return
        appCtx.toast(if (isAsr) "正在测试语音接口…" else "正在测试大模型接口…")
        viewLifecycleOwner.lifecycleScope.launch {
            val result: String = withContext(Dispatchers.IO) {
                val r: Result<String> = runCatching {
                    if (isAsr) {
                        EchoAsrClient(
                            primaryUrl = baseUrl,
                            backupUrl = backupUrl,
                            apiKey = apiKey,
                            timeoutSec = timeoutSec
                        ).testConnection()
                    } else {
                        EchoLlmClient(
                            primaryUrl = baseUrl,
                            backupUrl = backupUrl,
                            apiKey = apiKey,
                            timeoutSec = timeoutSec
                        ).testConnection()
                    }
                }.fold(
                    onSuccess = { it },
                    onFailure = { Result.failure(it) }
                )
                r.getOrElse { "测试失败：${it.message ?: "网络异常"}" }
            }
            val ctx = this@EchoOnlineModelsFragment.context ?: return@launch
            ctx.toast(result)
        }
    }
}
