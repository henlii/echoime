/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.os.Bundle
import android.view.View
import android.widget.EditText
import androidx.appcompat.app.AlertDialog
import androidx.lifecycle.lifecycleScope
import androidx.preference.Preference
import androidx.preference.PreferenceCategory
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointCatalog
import org.fcitx.fcitx5.android.echoime.rime.EchoDictPackManager
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.ui.main.modified.MySwitchPreference
import org.fcitx.fcitx5.android.utils.toast

/**
 * EchoIME 分类词库设置页：
 * 动态展示云端清单中的分类词库，支持按需开关即时生效与定期自动更新。
 */
class EchoDictPacksFragment : PaddingPreferenceFragment() {

    private val internalPrefs get() = AppPrefs.getInstance().internal

    private var syncNowPref: Preference? = null
    private var packsCategory: PreferenceCategory? = null
    private val packPrefs = LinkedHashMap<String, MySwitchPreference>()

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        val ctx = requireContext()
        packPrefs.clear()
        preferenceScreen = preferenceManager.createPreferenceScreen(ctx).apply {
            val topCat = PreferenceCategory(ctx).apply {
                isIconSpaceReserved = false
                title = "自动更新"
            }
            addPreference(topCat)

            topCat.addPreference(
                MySwitchPreference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "自动更新分类词库"
                    summary = "定期静默拉取已启用分类的新词，不打断打字"
                    isChecked = internalPrefs.dictAutoUpdate.getValue()
                    setOnPreferenceChangeListener { _, newVal ->
                        internalPrefs.dictAutoUpdate.setValue(newVal == true)
                        true
                    }
                }
            )

            syncNowPref = Preference(ctx).apply {
                isIconSpaceReserved = false
                isSingleLineTitle = false
                title = "立即检查更新"
                summary = "点击拉取最新分类词库清单与热词"
                setOnPreferenceClickListener {
                    val appCtx = context?.applicationContext ?: return@setOnPreferenceClickListener true
                    viewLifecycleOwner.lifecycleScope.launch {
                        val res = EchoDictPackManager.syncNow(appCtx, force = true)
                        if (!isAdded || activity?.isFinishing == true) return@launch
                        context?.toast(res.fold(onSuccess = { it }, onFailure = { "更新失败：${it.message}" }))
                    }
                    true
                }
            }.also { topCat.addPreference(it) }

            packsCategory = PreferenceCategory(ctx).apply {
                isIconSpaceReserved = false
                title = "分类词库（按需启用）"
            }.also { addPreference(it) }

            val advCat = PreferenceCategory(ctx).apply {
                isIconSpaceReserved = false
                title = "高级"
            }
            addPreference(advCat)

            advCat.addPreference(
                Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "自定义词库清单 URL"
                    summary = internalPrefs.dictManifestUrl.getValue()
                        .ifBlank { "默认（官方滚动词库）" }
                    setOnPreferenceClickListener {
                        val c = this@EchoDictPacksFragment.context ?: return@setOnPreferenceClickListener true
                        if (!isAdded || activity?.isFinishing == true) return@setOnPreferenceClickListener true
                        val input = EditText(c).apply {
                            setText(internalPrefs.dictManifestUrl.getValue())
                            hint = EchoDictPackManager.DEFAULT_MANIFEST_URL
                        }
                        AlertDialog.Builder(c)
                            .setTitle("自定义词库清单 URL")
                            .setView(input)
                            .setPositiveButton(R.string.save) { _, _ ->
                                val saved = input.text.toString().trim()
                                if (saved.isNotEmpty() && !EchoOnlineEndpointCatalog.isValidHttpUrl(saved)) {
                                    c.toast("请输入有效的 http:// 或 https:// 地址")
                                    return@setPositiveButton
                                }
                                internalPrefs.dictManifestUrl.setValue(saved)
                                summary = saved.ifBlank { "默认（官方滚动词库）" }
                            }
                            .setNegativeButton(android.R.string.cancel, null)
                            .show()
                        true
                    }
                }
            )
        }
        EchoDictPackManager.refreshUiState(ctx)
    }

    override fun onViewCreated(view: View, savedInstanceState: Bundle?) {
        super.onViewCreated(view, savedInstanceState)
        viewLifecycleOwner.lifecycleScope.launch {
            EchoDictPackManager.state.collectLatest { ui ->
                renderState(ui)
            }
        }
    }

    override fun onResume() {
        super.onResume()
        context?.let { EchoDictPackManager.refreshUiState(it) }
    }

    private fun renderState(ui: EchoDictPackManager.UiState) {
        val ctx = context ?: return
        syncNowPref?.isEnabled = !ui.syncing
        syncNowPref?.summary = when {
            ui.syncing -> "正在检查并同步分类词库…"
            ui.statusMessage.isNotBlank() -> ui.statusMessage
            else -> "点击拉取最新分类词库清单与热词"
        }

        val cat = packsCategory ?: return
        val incomingIds = ui.packs.map { it.id }
        if (packPrefs.keys.toList() != incomingIds) {
            cat.removeAll()
            packPrefs.clear()
            for (pack in ui.packs) {
                val pref = MySwitchPreference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = pack.name
                    isChecked = pack.enabled
                    setOnPreferenceChangeListener { _, newVal ->
                        val want = newVal == true
                        val appCtx = context?.applicationContext ?: return@setOnPreferenceChangeListener false
                        viewLifecycleOwner.lifecycleScope.launch {
                            val res = EchoDictPackManager.togglePack(appCtx, pack.id, want)
                            if (!isAdded || activity?.isFinishing == true) return@launch
                            context?.toast(res.fold(onSuccess = { it }, onFailure = { "操作失败：${it.message}" }))
                        }
                        true
                    }
                }
                packPrefs[pack.id] = pref
                cat.addPreference(pref)
            }
        }

        for (pack in ui.packs) {
            val pref = packPrefs[pack.id] ?: continue
            pref.title = pack.name
            if (pref.isChecked != pack.enabled) {
                pref.isChecked = pack.enabled
            }
            pref.isEnabled = !pack.downloading
            pref.summary = if (pack.downloading) {
                "正在下载并校验词库…"
            } else {
                buildString {
                    append(pack.description)
                    if (pack.wordCount > 0) append(" · ${pack.wordCount} 词")
                    if (pack.installed) append(" · 已安装")
                }
            }
        }
    }
}
