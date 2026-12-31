/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.os.Bundle
import androidx.annotation.StringRes
import androidx.appcompat.app.AlertDialog
import androidx.lifecycle.lifecycleScope
import androidx.preference.Preference
import androidx.preference.PreferenceCategory
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.prefs.ManagedPreference
import org.fcitx.fcitx5.android.echoime.ai.EchoPredictionHistoryStore
import org.fcitx.fcitx5.android.echoime.rime.EchoDictPackManager
import org.fcitx.fcitx5.android.echoime.rime.RimeGrammarManager
import org.fcitx.fcitx5.android.input.keyboard.KeyboardLayoutMode
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.ui.main.modified.MySwitchPreference
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import org.fcitx.fcitx5.android.utils.addCategory
import org.fcitx.fcitx5.android.utils.navigateWithAnim
import org.fcitx.fcitx5.android.utils.toast

/**
 * EchoIME 输入与词库设置页：
 * 集中管理拼音方案、模糊音、智能拼写纠错、分类词库与本地词组联想学习。
 */
class EchoInputDictFragment : PaddingPreferenceFragment() {

    private val voicePrefs get() = AppPrefs.getInstance().echoVoice
    private val predPrefs get() = AppPrefs.getInstance().echoPrediction

    private var layoutPref: Preference? = null
    private var schemaPref: Preference? = null
    private var fuzzyPref: Preference? = null
    private var dictPacksEntryPref: Preference? = null
    private var predHistoryClearPref: Preference? = null

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        val ctx = requireContext()
        preferenceScreen = preferenceManager.createPreferenceScreen(ctx).apply {
            addCategory("拼音与纠错") {
                isIconSpaceReserved = false
                layoutPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_keyboard_layout)
                    setOnPreferenceClickListener { pref ->
                        val options = KeyboardLayoutMode.entries
                        val labels = options.map { getString(it.stringRes) }.toTypedArray()
                        val cur = AppPrefs.getInstance().keyboard.chineseKeyboardLayout.getValue()
                        val checkedIdx = options.indexOf(cur).coerceAtLeast(0)
                        AlertDialog.Builder(requireContext())
                            .setTitle(R.string.echo_keyboard_layout)
                            .setSingleChoiceItems(labels, checkedIdx) { dialog, which ->
                                val chosen = options[which]
                                dialog.dismiss()
                                AppPrefs.getInstance().keyboard.chineseKeyboardLayout.setValue(chosen)
                                pref.summary = getString(chosen.stringRes)
                            }
                            .setNegativeButton(android.R.string.cancel, null)
                            .show()
                        true
                    }
                }.also { addPreference(it) }

                schemaPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "拼音方案"
                    summary = "全拼（默认）"
                    setOnPreferenceClickListener { pref ->
                        viewLifecycleOwner.lifecycleScope.launch {
                            val options = RimeGrammarManager.SUPPORTED_SCHEMAS
                            val labels = options.map { it.label }.toTypedArray()
                            val cur = withContext(Dispatchers.IO) { RimeGrammarManager.readActiveSchema() }
                            if (!isAdded) return@launch
                            val checkedIdx = options.indexOfFirst { it.id == cur }.coerceAtLeast(0)
                            AlertDialog.Builder(requireContext())
                                .setTitle("选择拼音方案")
                                .setSingleChoiceItems(labels, checkedIdx) { dialog, which ->
                                    val chosen = options[which]
                                    dialog.dismiss()
                                    pref.summary = chosen.label
                                    viewLifecycleOwner.lifecycleScope.launch {
                                        val res = withContext(Dispatchers.IO) {
                                            val fuzzy = RimeGrammarManager.readFuzzyFlags()
                                            RimeGrammarManager.applySchemaAndFuzzyAndDeploy(chosen.id, fuzzy)
                                        }
                                        val c = context ?: return@launch
                                        if (res.isSuccess) {
                                            c.toast("已切换为 ${chosen.label}")
                                        } else {
                                            c.toast("切换方案失败：${res.exceptionOrNull()?.message ?: "未知错误"}")
                                        }
                                    }
                                }
                                .setNegativeButton(android.R.string.cancel, null)
                                .show()
                        }
                        true
                    }
                }.also { addPreference(it) }

                fuzzyPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "模糊音设置"
                    summary = "未开启"
                    setOnPreferenceClickListener { pref ->
                        viewLifecycleOwner.lifecycleScope.launch {
                            val pairs = RimeGrammarManager.FUZZY_PAIRS
                            val labels = pairs.map { it.label }.toTypedArray()
                            val curSet = withContext(Dispatchers.IO) {
                                RimeGrammarManager.readFuzzyFlags().toMutableSet()
                            }
                            if (!isAdded) return@launch
                            val checked = BooleanArray(pairs.size) { pairs[it].key in curSet }
                            AlertDialog.Builder(requireContext())
                                .setTitle("模糊音设置")
                                .setMultiChoiceItems(labels, checked) { _, which, isChecked ->
                                    if (isChecked) curSet.add(pairs[which].key) else curSet.remove(pairs[which].key)
                                }
                                .setPositiveButton(android.R.string.ok) { _, _ ->
                                    pref.summary = if (curSet.isEmpty()) "未开启" else "已开启 ${curSet.size} 组模糊音"
                                    viewLifecycleOwner.lifecycleScope.launch {
                                        val res = withContext(Dispatchers.IO) {
                                            val schema = RimeGrammarManager.readActiveSchema()
                                            RimeGrammarManager.applySchemaAndFuzzyAndDeploy(schema, curSet)
                                        }
                                        val c = context ?: return@launch
                                        if (res.isSuccess) {
                                            c.toast("模糊音设置已生效")
                                        } else {
                                            c.toast("保存模糊音失败：${res.exceptionOrNull()?.message ?: "未知错误"}")
                                        }
                                    }
                                }
                                .setNegativeButton(android.R.string.cancel, null)
                                .show()
                        }
                        true
                    }
                }.also { addPreference(it) }

                MySwitchPreference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "智能拼写纠错"
                    summary = "支持邻键误触、错序与漏打，默认开启"
                    isChecked = voicePrefs.spellingCorrectionEnabled.getValue()
                    setOnPreferenceChangeListener { _, newValue ->
                        val enabled = newValue as? Boolean ?: return@setOnPreferenceChangeListener false
                        voicePrefs.spellingCorrectionEnabled.setValue(enabled)
                        viewLifecycleOwner.lifecycleScope.launch {
                            val res = withContext(Dispatchers.IO) {
                                RimeGrammarManager.setSpellingCorrectionAndDeploy(enabled)
                            }
                            val c = context ?: return@launch
                            if (res.isSuccess) {
                                c.toast(if (enabled) "已开启智能拼写纠错" else "已关闭智能拼写纠错")
                            } else {
                                c.toast("更新拼写纠错失败：${res.exceptionOrNull()?.message ?: "未知错误"}")
                            }
                        }
                        true
                    }
                }.also { addPreference(it) }

                MySwitchPreference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "中英文自动留白"
                    summary = "打字和语音上屏时自动在汉字与英文/数字之间补空格"
                    isChecked = voicePrefs.autoSpaceCnEn.getValue()
                    setOnPreferenceChangeListener { _, newValue ->
                        val enabled = newValue as? Boolean ?: return@setOnPreferenceChangeListener false
                        voicePrefs.autoSpaceCnEn.setValue(enabled)
                        true
                    }
                }.also { addPreference(it) }
            }

            addCategory("标点与符号") {
                isIconSpaceReserved = false
                MySwitchPreference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "符号自动转换"
                    summary = "数字间部分符号处理为英文标点，例如 12：00 替换为 12:00"
                    isChecked = voicePrefs.autoConvertSymbol.getValue()
                    setOnPreferenceChangeListener { _, newValue ->
                        val enabled = newValue as? Boolean ?: return@setOnPreferenceChangeListener false
                        voicePrefs.autoConvertSymbol.setValue(enabled)
                        viewLifecycleOwner.lifecycleScope.launch {
                            val res = withContext(Dispatchers.IO) {
                                RimeGrammarManager.syncPunctSettingsAndReload()
                            }
                            val c = context ?: return@launch
                            if (res.isFailure) {
                                c.toast("更新符号设置失败：${res.exceptionOrNull()?.message ?: "未知错误"}")
                            }
                        }
                        true
                    }
                }.also { addPreference(it) }

                MySwitchPreference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "符号自动补全"
                    summary = "自动补全成对符号的右半部分，例如输入左括号（ 时，将自动补全右括号 ）"
                    isChecked = voicePrefs.autoPairPunct.getValue()
                    setOnPreferenceChangeListener { _, newValue ->
                        val enabled = newValue as? Boolean ?: return@setOnPreferenceChangeListener false
                        voicePrefs.autoPairPunct.setValue(enabled)
                        viewLifecycleOwner.lifecycleScope.launch {
                            val res = withContext(Dispatchers.IO) {
                                RimeGrammarManager.syncPunctSettingsAndReload()
                            }
                            val c = context ?: return@launch
                            if (res.isFailure) {
                                c.toast("更新符号设置失败：${res.exceptionOrNull()?.message ?: "未知错误"}")
                            }
                        }
                        true
                    }
                }.also { addPreference(it) }
            }

            addCategory("词库管理") {
                isIconSpaceReserved = false
                dictPacksEntryPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "分类词库"
                    widgetLayoutResource = R.layout.echo_preference_chevron
                    setOnPreferenceClickListener {
                        navigateWithAnim(SettingsRoute.EchoDictPacks)
                        true
                    }
                }.also { addPreference(it) }
            }

            addCategory("词组联想与学习") {
                isIconSpaceReserved = false
                addSwitchPref(
                    title = R.string.echo_local_prediction,
                    summary = R.string.echo_local_prediction_summary,
                    pref = predPrefs.localPrediction
                )
                addSwitchPref(
                    title = R.string.echo_pred_history_enabled,
                    summary = R.string.echo_pred_history_enabled_summary,
                    pref = predPrefs.historyLearningEnabled
                ) {
                    refreshStatuses()
                }
                predHistoryClearPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_pred_history_clear)
                    setOnPreferenceClickListener {
                        AlertDialog.Builder(requireContext())
                            .setTitle(R.string.echo_pred_history_clear)
                            .setMessage(R.string.echo_pred_history_clear_confirm)
                            .setPositiveButton(android.R.string.ok) { _, _ ->
                                viewLifecycleOwner.lifecycleScope.launch {
                                    val c = context ?: return@launch
                                    withContext(Dispatchers.IO) {
                                        EchoPredictionHistoryStore.getInstance(c).clearAll()
                                    }
                                    refreshStatuses()
                                    c.toast(R.string.echo_pred_history_cleared_toast)
                                }
                            }
                            .setNegativeButton(android.R.string.cancel, null)
                            .show()
                        true
                    }
                }.also { addPreference(it) }
                addSwitchPref(
                    title = R.string.echo_pred_clipboard_enabled,
                    summary = R.string.echo_pred_clipboard_enabled_summary,
                    pref = predPrefs.clipboardAssistEnabled
                )
            }
        }
    }

    override fun onResume() {
        super.onResume()
        refreshStatuses()
    }

    private fun refreshStatuses() {
        if (!isAdded) return
        layoutPref?.summary = getString(AppPrefs.getInstance().keyboard.chineseKeyboardLayout.getValue().stringRes)
        val dictEnabled = EchoDictPackManager.enabledCount()
        val dictAuto = AppPrefs.getInstance().internal.dictAutoUpdate.getValue()
        dictPacksEntryPref?.summary =
            "已启用 $dictEnabled 个分类 · ${if (dictAuto) "自动更新" else "手动更新"}"

        val ctx = context ?: return
        if (view == null) return
        viewLifecycleOwner.lifecycleScope.launch {
            val (schemaLabel, fuzzyCount, stats) = withContext(Dispatchers.IO) {
                val activeId = RimeGrammarManager.readActiveSchema()
                val label = RimeGrammarManager.SUPPORTED_SCHEMAS
                    .firstOrNull { it.id == activeId }?.label ?: "全拼（默认）"
                val fuzzy = RimeGrammarManager.readFuzzyFlags().size
                val hist = EchoPredictionHistoryStore.getInstance(ctx).stats()
                Triple(label, fuzzy, hist)
            }
            if (!isAdded) return@launch
            schemaPref?.summary = schemaLabel
            fuzzyPref?.summary = if (fuzzyCount == 0) "未开启" else "已开启 $fuzzyCount 组模糊音"
            val (phrases, transitions) = stats
            predHistoryClearPref?.isVisible =
                predPrefs.historyLearningEnabled.getValue() || phrases > 0 || transitions > 0
            predHistoryClearPref?.summary = getString(
                R.string.echo_pred_history_stats_summary,
                phrases,
                transitions
            )
        }
    }

    private fun PreferenceCategory.addSwitchPref(
        @StringRes title: Int,
        @StringRes summary: Int,
        pref: ManagedPreference.PBool,
        onChanged: ((Boolean) -> Unit)? = null
    ): MySwitchPreference = MySwitchPreference(context).apply {
        key = pref.key
        setTitle(title)
        setSummary(summary)
        isIconSpaceReserved = false
        isSingleLineTitle = false
        isChecked = pref.getValue()
        setOnPreferenceChangeListener { _, newValue ->
            val v = newValue as? Boolean ?: return@setOnPreferenceChangeListener false
            pref.setValue(v)
            onChanged?.invoke(v)
            true
        }
    }.also { addPreference(it) }
}
