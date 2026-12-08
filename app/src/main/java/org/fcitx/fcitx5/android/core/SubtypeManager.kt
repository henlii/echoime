/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2023 Fcitx5 for Android Contributors
 */

package org.fcitx.fcitx5.android.core

import android.os.Build
import android.view.inputmethod.InputMethodSubtype
import android.view.inputmethod.InputMethodSubtype.InputMethodSubtypeBuilder
import androidx.annotation.RequiresApi
import org.fcitx.fcitx5.android.utils.InputMethodUtil
import org.fcitx.fcitx5.android.utils.appContext
import org.fcitx.fcitx5.android.utils.inputMethodManager
import java.util.concurrent.ConcurrentHashMap

object SubtypeManager {

    private const val MODE_KEYBOARD = "keyboard"

    private const val IM_KEYBOARD = "keyboard-us"

    private val knownSubtypes = ConcurrentHashMap<String, InputMethodSubtype>()

    fun subtypeOf(inputMethod: String): InputMethodSubtype? {
        return knownSubtypes[inputMethod]
    }

    fun inputMethodOf(subtype: InputMethodSubtype): String {
        return subtype.extraValue.ifEmpty { IM_KEYBOARD }
    }

    fun inputMethodOfOrNull(subtype: InputMethodSubtype): String? {
        return subtype.extraValue.ifEmpty { null }
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    @Synchronized
    fun syncWith(inputMethods: Array<InputMethodEntry>) {
        knownSubtypes.clear()
        val imm = appContext.inputMethodManager
        val imiId = InputMethodUtil.componentName
        // 合并为单一系统键盘（使用 res/xml/input_method.xml 中的静态统一 subtype），
        // 清空动态追加的多语言子类型，避免系统输入法列表出现中/英两个重复键盘；
        // 中英文切换由键盘内「中/英」键或 Fcitx 内部切换完成。
        @Suppress("DEPRECATION")
        imm.setAdditionalInputMethodSubtypes(imiId, emptyArray())
        imm.setExplicitlyEnabledInputMethodSubtypes(imiId, IntArray(0))
    }
}
