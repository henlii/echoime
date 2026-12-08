/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.content.Context
import android.view.View
import android.widget.ImageButton
import androidx.annotation.StringRes
import androidx.preference.PreferenceCategory
import androidx.preference.PreferenceScreen
import androidx.preference.PreferenceViewHolder
import org.fcitx.fcitx5.android.R

/**
 * 带右侧圆形「!」说明按钮的设置分组标题：
 * 点击「!」弹出该分组对应的图文说明弹窗。
 */
class EchoHelpCategory(
    context: Context,
    private val helpSection: EchoHelpSection? = null
) : PreferenceCategory(context) {

    init {
        layoutResource = R.layout.echo_preference_category_help
        isIconSpaceReserved = false
    }

    override fun onBindViewHolder(holder: PreferenceViewHolder) {
        super.onBindViewHolder(holder)
        val helpBtn = holder.findViewById(R.id.echo_category_help_btn) as? ImageButton ?: return
        val section = helpSection
        if (section == null) {
            helpBtn.visibility = View.GONE
            helpBtn.setOnClickListener(null)
        } else {
            helpBtn.visibility = View.VISIBLE
            helpBtn.setOnClickListener {
                EchoHelpDialog.show(context, section)
            }
        }
    }
}

fun PreferenceScreen.addHelpCategory(
    title: String,
    helpSection: EchoHelpSection?,
    block: PreferenceCategory.() -> Unit
) {
    val category = EchoHelpCategory(context, helpSection).apply {
        setTitle(title)
    }
    addPreference(category)
    block.invoke(category)
}

fun PreferenceScreen.addHelpCategory(
    @StringRes title: Int,
    helpSection: EchoHelpSection?,
    block: PreferenceCategory.() -> Unit
) {
    addHelpCategory(context.getString(title), helpSection, block)
}
