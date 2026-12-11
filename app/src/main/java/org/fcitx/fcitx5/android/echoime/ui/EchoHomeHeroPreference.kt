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

        versionTv?.text = "v${BuildConfig.VERSION_NAME}"
        val imeReady = InputMethodUtil.isEnabled() && InputMethodUtil.isSelected()
        subtitleTv?.text = context.getString(
            if (imeReady) R.string.echo_home_hero_subtitle_ready else R.string.echo_home_hero_subtitle_setup
        )
    }

    fun refresh() {
        notifyChanged()
    }
}
