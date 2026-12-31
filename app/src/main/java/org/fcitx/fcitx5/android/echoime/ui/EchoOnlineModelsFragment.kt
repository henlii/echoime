/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.os.Bundle
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.View
import android.widget.AdapterView
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.ScrollView
import android.widget.Spinner
import android.widget.TextView
import androidx.appcompat.app.AlertDialog
import androidx.lifecycle.lifecycleScope
import androidx.preference.Preference
import androidx.preference.PreferenceCategory
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrClient
import org.fcitx.fcitx5.android.echoime.ai.EchoConfiguredModel
import org.fcitx.fcitx5.android.echoime.ai.EchoConfiguredModelStore
import org.fcitx.fcitx5.android.echoime.ai.EchoLlmClient
import org.fcitx.fcitx5.android.echoime.ai.EchoModelKind
import org.fcitx.fcitx5.android.echoime.ai.EchoModelProvider
import org.fcitx.fcitx5.android.echoime.ai.EchoModelProviderCatalog
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointCatalog
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.utils.toast
import splitties.dimensions.dp

/**
 * 纯模型配置页：仅管理已配置的模型列表（每条对应一个供应商的一个模型），不含使用配置。
 * 具体功能（语音识别、AI 润色、AI 助手、云端预测）在各自使用处直接选择此处配好的模型。
 */
class EchoOnlineModelsFragment : PaddingPreferenceFragment() {

    private val voicePrefs get() = AppPrefs.getInstance().echoVoice

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        org.fcitx.fcitx5.android.echoime.ai.EchoBilingualVoiceHelper.migrateDefaultsIfNeeded(voicePrefs)
        preferenceScreen = preferenceManager.createPreferenceScreen(requireContext())
        rebuildScreen()
    }

    override fun onResume() {
        super.onResume()
        rebuildScreen()
    }

    private fun rebuildScreen() {
        val ctx = context ?: return
        val screen = preferenceScreen ?: return
        screen.removeAll()

        val models = EchoConfiguredModelStore.loadAll(voicePrefs)

        val actionCat = PreferenceCategory(ctx).apply {
            isIconSpaceReserved = false
            title = "在线模型"
        }
        screen.addPreference(actionCat)
        actionCat.addPreference(
            Preference(ctx).apply {
                isIconSpaceReserved = false
                isSingleLineTitle = false
                title = "+ 添加模型"
                summary = "新增在线大模型或语音识别模型"
                setOnPreferenceClickListener {
                    showModelEditor(null)
                    true
                }
            }
        )

        val listCat = PreferenceCategory(ctx).apply {
            isIconSpaceReserved = false
            title = "已配置的模型（${models.size}）"
        }
        screen.addPreference(listCat)

        if (models.isEmpty()) {
            listCat.addPreference(
                Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSelectable = false
                    title = "暂无已配置模型"
                    summary = "点击上方「+ 添加模型」新增大模型或在线语音模型，配置完成后可在语音与 AI 设置中直接选用"
                }
            )
            return
        }

        models.forEach { item ->
            val kindTag = if (item.kind == EchoModelKind.ASR) "[语音 ASR]" else "[大模型 LLM]"
            val keyHint = if (item.apiKey.isNotBlank()) {
                "Key ${EchoModelProviderCatalog.maskApiKey(item.apiKey)}"
            } else {
                "无 Key"
            }
            val providerPrefix = item.providerName.takeIf { it.isNotBlank() }?.let { "$it · " }.orEmpty()
            listCat.addPreference(
                Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "$kindTag ${item.name}"
                    summary = "$providerPrefix${item.model} · $keyHint"
                    setOnPreferenceClickListener {
                        showModelEditor(item)
                        true
                    }
                }
            )
        }
    }

    private fun showModelEditor(existing: EchoConfiguredModel?) {
        val ctx = requireContext()
        val isNew = existing == null
        val allModels = EchoConfiguredModelStore.loadAll(voicePrefs)
        val templates = EchoModelProviderCatalog.BUILTIN_PROVIDERS

        val root = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(ctx.dp(20), ctx.dp(12), ctx.dp(20), ctx.dp(6))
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

        // 1. 模型类型
        addLabel("模型类型")
        val kindSpinner = Spinner(ctx).apply {
            adapter = ArrayAdapter(
                ctx,
                android.R.layout.simple_spinner_dropdown_item,
                listOf("大模型（LLM）", "语音识别（ASR）")
            )
            setSelection(if (existing?.kind == EchoModelKind.ASR) 1 else 0)
        }
        root.addView(kindSpinner)

        // 2. 常用供应商模板快填
        addLabel("常用供应商模板（可选，点选自动填充地址）")
        val templateNames = listOf("自定义 / 不使用模板") + templates.map { it.name }
        val templateSpinner = Spinner(ctx).apply {
            adapter = ArrayAdapter(ctx, android.R.layout.simple_spinner_dropdown_item, templateNames)
            val initIdx = existing?.providerId?.let { pid ->
                templates.indexOfFirst { it.id == pid }.takeIf { it >= 0 }?.plus(1)
            } ?: 0
            setSelection(initIdx)
        }
        root.addView(templateSpinner)

        addLabel("供应商名称")
        val providerNameInput = EditText(ctx).apply {
            hint = "如：硅基流动 / DeepSeek / 自建网关"
            setText(existing?.providerName.orEmpty())
        }
        root.addView(providerNameInput)

        addLabel("配置备注名（可选，留空自动用「供应商 · 模型」）")
        val nameInput = EditText(ctx).apply {
            hint = "例如：硅基流动 · Qwen2.5"
            setText(existing?.name.orEmpty())
        }
        root.addView(nameInput)

        addLabel("API 接口地址（Base URL）")
        val urlInput = EditText(ctx).apply {
            hint = "https://api.example.com/v1"
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            setText(existing?.baseUrl.orEmpty())
        }
        root.addView(urlInput)

        val backupUrlInput = EditText(ctx).apply {
            hint = "主地址不可达时自动切换"
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            setText(existing?.backupUrl.orEmpty())
        }

        addLabel("API Key（本地 Ollama 可留空）")
        val keyInput = EditText(ctx).apply {
            hint = if (!isNew && existing!!.apiKey.isNotBlank()) {
                "已保存（${EchoModelProviderCatalog.maskApiKey(existing.apiKey)}），留空保持不变"
            } else {
                "输入 API Key"
            }
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        }
        root.addView(keyInput)

        // 同 Base URL 一键复用已有 Key 按钮
        var reusedKey: String? = null
        val reuseKeyBtn = Button(ctx).apply {
            textSize = 12f
            visibility = View.GONE
        }
        root.addView(reuseKeyBtn)

        fun refreshReuseKeyHint() {
            val u = urlInput.text.toString().trim()
            val match = if (u.isNotEmpty()) {
                allModels.firstOrNull {
                    it.apiKey.isNotBlank() &&
                        it.baseUrl.equals(u, ignoreCase = true) &&
                        (isNew || it.id != existing?.id)
                }
            } else null
            if (match != null) {
                reuseKeyBtn.visibility = View.VISIBLE
                reuseKeyBtn.text = if (reusedKey != null) {
                    "已复用「${match.name}」的 API Key"
                } else {
                    "复用「${match.name}」的 API Key"
                }
                reuseKeyBtn.setOnClickListener {
                    reusedKey = match.apiKey
                    keyInput.setText("")
                    keyInput.hint = "已选用「${match.name}」的 API Key"
                    reuseKeyBtn.text = "已复用「${match.name}」的 API Key"
                }
            } else {
                reuseKeyBtn.visibility = View.GONE
            }
        }
        refreshReuseKeyHint()
        urlInput.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) = Unit
            override fun afterTextChanged(s: Editable?) {
                reusedKey = null
                refreshReuseKeyHint()
            }
        })

        fun resolveCurrentKey(): String {
            val typed = keyInput.text.toString().trim()
            return when {
                typed.isNotEmpty() -> typed
                reusedKey != null -> reusedKey!!
                !isNew -> existing!!.apiKey
                else -> ""
            }
        }

        // 模型 ID + 获取模型按钮
        val modelHeaderRow = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, ctx.dp(10), 0, ctx.dp(2))
        }
        modelHeaderRow.addView(
            TextView(ctx).apply {
                text = "模型 ID"
                textSize = 12.5f
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        )
        val fetchBtn = Button(ctx).apply {
            text = "获取模型"
            textSize = 12f
        }
        modelHeaderRow.addView(fetchBtn)
        root.addView(modelHeaderRow)

        val modelInput = EditText(ctx).apply {
            hint = "如 deepseek-chat 或 FunAudioLLM/SenseVoiceSmall"
            setText(existing?.model.orEmpty())
        }
        root.addView(modelInput)

        val chipContainer = LinearLayout(ctx).apply { orientation = LinearLayout.HORIZONTAL }
        val chipScroll = HorizontalScrollView(ctx).apply { addView(chipContainer) }
        root.addView(chipScroll)

        fun refreshTemplateChips(tpl: EchoModelProvider?, isAsr: Boolean) {
            chipContainer.removeAllViews()
            val list = if (isAsr) tpl?.asrModels.orEmpty() else tpl?.llmModels.orEmpty()
            chipScroll.visibility = if (list.isEmpty()) View.GONE else View.VISIBLE
            list.forEach { m ->
                chipContainer.addView(
                    Button(ctx).apply {
                        text = m
                        textSize = 11.5f
                        setOnClickListener { modelInput.setText(m) }
                    }
                )
            }
        }

        val langLabel = TextView(ctx).apply {
            text = "语音识别语言（留空自动识别中英，可填 zh / en）"
            textSize = 12.5f
            setPadding(0, ctx.dp(8), 0, ctx.dp(2))
        }
        val langInput = EditText(ctx).apply {
            hint = "留空自动检测（推荐，支持中英混说）"
            setText(existing?.language ?: "")
        }
        root.addView(langLabel)
        root.addView(langInput)

        fun updateAsrVisibility() {
            val isAsr = kindSpinner.selectedItemPosition == 1
            langLabel.visibility = if (isAsr) View.VISIBLE else View.GONE
            langInput.visibility = if (isAsr) View.VISIBLE else View.GONE
            val tplIdx = templateSpinner.selectedItemPosition - 1
            refreshTemplateChips(templates.getOrNull(tplIdx), isAsr)
        }
        updateAsrVisibility()

        kindSpinner.onItemSelectedListener = object : AdapterView.OnItemSelectedListener {
            override fun onItemSelected(parent: AdapterView<*>?, view: View?, pos: Int, id: Long) {
                updateAsrVisibility()
            }
            override fun onNothingSelected(parent: AdapterView<*>?) = Unit
        }

        var initialTemplateSkip = true
        templateSpinner.onItemSelectedListener = object : AdapterView.OnItemSelectedListener {
            override fun onItemSelected(parent: AdapterView<*>?, view: View?, pos: Int, id: Long) {
                if (initialTemplateSkip) {
                    initialTemplateSkip = false
                    updateAsrVisibility()
                    return
                }
                val tpl = templates.getOrNull(pos - 1) ?: run {
                    updateAsrVisibility()
                    return
                }
                providerNameInput.setText(tpl.name)
                urlInput.setText(tpl.baseUrl)
                val isAsr = kindSpinner.selectedItemPosition == 1
                val suggested = if (isAsr) tpl.asrModels.firstOrNull() else tpl.llmModels.firstOrNull()
                if (!suggested.isNullOrBlank() && (isNew || modelInput.text.isBlank())) {
                    modelInput.setText(suggested)
                }
                refreshTemplateChips(tpl, isAsr)
                refreshReuseKeyHint()
            }
            override fun onNothingSelected(parent: AdapterView<*>?) = Unit
        }

        // 在线拉取 /models 弹窗
        val fetchedCache = mutableMapOf<String, List<String>>()
        fun showRemoteModelsPicker(models: List<String>, isAsr: Boolean) {
            if (!isAdded || activity?.isFinishing == true) return
            val pickerRoot = LinearLayout(ctx).apply {
                orientation = LinearLayout.VERTICAL
                setPadding(ctx.dp(16), ctx.dp(8), ctx.dp(16), ctx.dp(4))
            }
            val searchInput = EditText(ctx).apply {
                hint = if (isAsr) "搜索语音模型，如 whisper / sensevoice…" else "搜索模型，如 qwen / deepseek / gpt…"
            }
            pickerRoot.addView(searchInput)
            val audioCount = models.count { EchoLlmClient.isLikelyAsrModel(it) }
            val asrOnlyCheck = CheckBox(ctx).apply {
                text = "仅看语音模型（$audioCount / ${models.size}）"
                isChecked = isAsr && audioCount > 0
                visibility = if (isAsr && audioCount > 0) View.VISIBLE else View.GONE
            }
            pickerRoot.addView(asrOnlyCheck)
            val filtered = mutableListOf<String>()
            val adapter = ArrayAdapter(ctx, android.R.layout.simple_list_item_1, filtered)
            val listView = ListView(ctx).apply { this.adapter = adapter }
            pickerRoot.addView(
                listView,
                LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, ctx.dp(300))
            )
            fun applyFilter() {
                val q = searchInput.text.toString().trim().lowercase()
                val base = if (asrOnlyCheck.visibility == View.VISIBLE && asrOnlyCheck.isChecked) {
                    models.filter { EchoLlmClient.isLikelyAsrModel(it) }
                } else models
                filtered.clear()
                filtered.addAll(if (q.isEmpty()) base else base.filter { it.lowercase().contains(q) })
                adapter.notifyDataSetChanged()
            }
            applyFilter()
            searchInput.addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
                override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) = Unit
                override fun afterTextChanged(s: Editable?) = applyFilter()
            })
            asrOnlyCheck.setOnCheckedChangeListener { _, _ -> applyFilter() }
            val pickerDialog = AlertDialog.Builder(ctx)
                .setTitle("选择模型（共 ${models.size} 个）")
                .setView(pickerRoot)
                .setNegativeButton(android.R.string.cancel, null)
                .create()
            listView.setOnItemClickListener { _, _, pos, _ ->
                filtered.getOrNull(pos)?.let { modelInput.setText(it) }
                pickerDialog.dismiss()
            }
            pickerDialog.show()
        }

        fetchBtn.setOnClickListener {
            val url = urlInput.text.toString().trim()
            if (url.isEmpty()) {
                ctx.toast("请先填写 API 接口地址")
                return@setOnClickListener
            }
            if (!EchoOnlineEndpointCatalog.isValidHttpUrl(url)) {
                ctx.toast("接口地址必须以 http:// 或 https:// 开头且包含有效主机名")
                return@setOnClickListener
            }
            val backup = backupUrlInput.text.toString().trim()
            if (backup.isNotEmpty() && !EchoOnlineEndpointCatalog.isValidHttpUrl(backup)) {
                ctx.toast("备用地址必须以 http:// 或 https:// 开头且包含有效主机名")
                return@setOnClickListener
            }
            val key = resolveCurrentKey()
            val isAsr = kindSpinner.selectedItemPosition == 1
            val cacheKey = "$url|$backup|${key.hashCode()}"
            fetchedCache[cacheKey]?.let { cached ->
                showRemoteModelsPicker(cached, isAsr)
                return@setOnClickListener
            }
            fetchBtn.isEnabled = false
            fetchBtn.text = "获取中…"
            viewLifecycleOwner.lifecycleScope.launch {
                val res = withContext(Dispatchers.IO) {
                    EchoLlmClient(
                        primaryUrl = url,
                        backupUrl = backup,
                        apiKey = key,
                        timeoutSec = 20
                    ).fetchModels()
                }
                if (!isAdded || activity?.isFinishing == true) return@launch
                fetchBtn.isEnabled = true
                fetchBtn.text = "获取模型"
                res.onSuccess { list ->
                    fetchedCache[cacheKey] = list
                    context?.toast("已获取 ${list.size} 个模型")
                    showRemoteModelsPicker(list, isAsr)
                }.onFailure { err ->
                    context?.toast("获取模型失败：${err.message ?: "网络异常"}")
                }
            }
        }

        var advancedExpanded = existing?.backupUrl?.isNotBlank() == true || (existing?.timeoutSec ?: 20) != 20
        val advancedContainer = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            visibility = if (advancedExpanded) View.VISIBLE else View.GONE
        }
        advancedContainer.addView(
            TextView(ctx).apply {
                text = "备用地址（可选）"
                textSize = 12.5f
                setPadding(0, ctx.dp(8), 0, ctx.dp(2))
            }
        )
        advancedContainer.addView(backupUrlInput)
        advancedContainer.addView(
            TextView(ctx).apply {
                text = "超时时间（秒）"
                textSize = 12.5f
                setPadding(0, ctx.dp(8), 0, ctx.dp(2))
            }
        )
        val timeoutInput = EditText(ctx).apply {
            inputType = InputType.TYPE_CLASS_NUMBER
            setText((existing?.timeoutSec ?: 20).toString())
        }
        advancedContainer.addView(timeoutInput)

        val advancedToggle = TextView(ctx).apply {
            text = if (advancedExpanded) "▾ 收起高级选项（备用地址 / 超时）" else "▸ 展开高级选项（备用地址 / 超时）"
            textSize = 12.5f
            setPadding(0, ctx.dp(10), 0, ctx.dp(4))
            setOnClickListener {
                advancedExpanded = !advancedExpanded
                advancedContainer.visibility = if (advancedExpanded) View.VISIBLE else View.GONE
                text = if (advancedExpanded) "▾ 收起高级选项（备用地址 / 超时）" else "▸ 展开高级选项（备用地址 / 超时）"
            }
        }
        root.addView(advancedToggle)
        root.addView(advancedContainer)

        val testBtn = Button(ctx).apply {
            text = "测试连通"
            setOnClickListener {
                val url = urlInput.text.toString().trim()
                if (url.isEmpty()) {
                    ctx.toast("请先填写接口地址")
                    return@setOnClickListener
                }
                if (!EchoOnlineEndpointCatalog.isValidHttpUrl(url)) {
                    ctx.toast("接口地址必须以 http:// 或 https:// 开头且包含有效主机名")
                    return@setOnClickListener
                }
                val isAsr = kindSpinner.selectedItemPosition == 1
                val key = resolveCurrentKey()
                val backup = backupUrlInput.text.toString().trim()
                if (backup.isNotEmpty() && !EchoOnlineEndpointCatalog.isValidHttpUrl(backup)) {
                    ctx.toast("备用地址必须以 http:// 或 https:// 开头且包含有效主机名")
                    return@setOnClickListener
                }
                val timeout = timeoutInput.text.toString().toIntOrNull()?.coerceIn(5, 120) ?: 20
                ctx.toast("正在测试连通性…")
                viewLifecycleOwner.lifecycleScope.launch {
                    val res = withContext(Dispatchers.IO) {
                        if (isAsr) {
                            EchoAsrClient(url, backup, key, timeout).testConnection()
                        } else {
                            EchoLlmClient(url, backup, key, timeout).testConnection()
                        }
                    }
                    if (!isAdded || activity?.isFinishing == true) return@launch
                    context?.toast(res.fold(onSuccess = { it }, onFailure = { "连通失败：${it.message}" }))
                }
            }
        }
        root.addView(testBtn)

        val scroll = ScrollView(ctx).apply { addView(root) }
        val builder = AlertDialog.Builder(ctx)
            .setTitle(if (isNew) "添加模型" else "编辑模型")
            .setView(scroll)
            .setPositiveButton("保存", null)
            .setNegativeButton(android.R.string.cancel, null)

        if (!isNew) {
            builder.setNeutralButton("删除") { _, _ ->
                EchoConfiguredModelStore.delete(voicePrefs, existing!!.id)
                ctx.toast("已删除模型配置")
                rebuildScreen()
            }
        }
        val dialog = builder.create()
        dialog.setOnShowListener {
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
                val url = urlInput.text.toString().trim()
                val mdl = modelInput.text.toString().trim()
                if (url.isEmpty() || mdl.isEmpty()) {
                    ctx.toast("请填写接口地址和模型 ID")
                    return@setOnClickListener
                }
                if (!EchoOnlineEndpointCatalog.isValidHttpUrl(url)) {
                    ctx.toast("接口地址必须以 http:// 或 https:// 开头且包含有效主机名")
                    return@setOnClickListener
                }
                val backup = backupUrlInput.text.toString().trim()
                if (backup.isNotEmpty() && !EchoOnlineEndpointCatalog.isValidHttpUrl(backup)) {
                    ctx.toast("备用地址必须以 http:// 或 https:// 开头且包含有效主机名")
                    return@setOnClickListener
                }
                val tplIdx = templateSpinner.selectedItemPosition - 1
                val tpl = templates.getOrNull(tplIdx)
                val item = EchoConfiguredModel(
                    id = existing?.id.orEmpty(),
                    name = nameInput.text.toString().trim(),
                    kind = if (kindSpinner.selectedItemPosition == 1) EchoModelKind.ASR else EchoModelKind.LLM,
                    providerId = tpl?.id ?: (existing?.providerId ?: "custom"),
                    providerName = providerNameInput.text.toString().trim(),
                    baseUrl = url,
                    backupUrl = backup,
                    apiKey = resolveCurrentKey(),
                    model = mdl,
                    language = langInput.text.toString().trim(),
                    timeoutSec = timeoutInput.text.toString().toIntOrNull()?.coerceIn(5, 120) ?: 20
                )
                EchoConfiguredModelStore.upsert(voicePrefs, item)
                ctx.toast("模型配置已保存")
                dialog.dismiss()
                rebuildScreen()
            }
        }
        dialog.show()
    }
}
