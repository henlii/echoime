/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.content.Context
import android.widget.TextView
import androidx.preference.Preference
import androidx.preference.PreferenceViewHolder
import org.fcitx.fcitx5.android.BuildConfig
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.ui.setup.SetupActivity
import org.fcitx.fcitx5.android.utils.InputMethodUtil
import org.fcitx.fcitx5.android.utils.startActivity

/**
 * 首页顶部 EchoIME 品牌与实时状态概览卡片。
 */
class EchoHomeHeroPreference(context: Context) : Preference(context) {

    var onSetupClick: (() -> Unit)? = null

    init {
        layoutResource = R.layout.echo_home_hero
        isIconSpaceReserved = false
        setOnPreferenceClickListener {
            if (!InputMethodUtil.isEnabled() || !InputMethodUtil.isSelected()) {
                val cb = onSetupClick
                if (cb != null) {
                    cb()
                } else {
                    context.startActivity<SetupActivity>()
                }
                true
            } else {
                false
            }
        }
    }

    override fun onBindViewHolder(holder: PreferenceViewHolder) {
        super.onBindViewHolder(holder)
        val versionTv = holder.findViewById(R.id.echo_hero_version) as? TextView
        val subtitleTv = holder.findViewById(R.id.echo_hero_subtitle) as? TextView
        val imeChip = holder.findViewById(R.id.echo_hero_chip_ime) as? TextView
        val voiceChip = holder.findViewById(R.id.echo_hero_chip_voice) as? TextView
        val syncChip = holder.findViewById(R.id.echo_hero_chip_sync) as? TextView

        versionTv?.text = "v${BuildConfig.VERSION_NAME}"

        val imeReady = InputMethodUtil.isEnabled() && InputMethodUtil.isSelected()
        imeChip?.text = context.getString(
            if (imeReady) R.string.echo_home_chip_ime_ready else R.string.echo_home_chip_ime_setup
        )

        val voicePrefs = AppPrefs.getInstance().echoVoice
        val isOffline = voicePrefs.asrEngineMode.getValue() == "offline"
        voiceChip?.text = context.getString(
            if (isOffline) R.string.echo_home_chip_voice_offline else R.string.echo_home_chip_voice_online
        )

        val syncPrefs = AppPrefs.getInstance().echoSync
        val syncOn = syncPrefs.scEnabled.getValue() || syncPrefs.rimeSyncEnabled.getValue()
        syncChip?.text = context.getString(
            if (syncOn) R.string.echo_home_chip_sync_on else R.string.echo_home_chip_sync_off
        )

        subtitleTv?.text = context.getString(
            if (imeReady) R.string.echo_home_hero_subtitle_ready else R.string.echo_home_hero_subtitle_setup
        )
    }

    fun refresh() {
        notifyChanged()
    }
}
