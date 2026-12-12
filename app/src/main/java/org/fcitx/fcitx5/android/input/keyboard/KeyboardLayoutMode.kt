/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.input.keyboard

import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.ManagedPreferenceEnum

enum class KeyboardLayoutMode(override val stringRes: Int) : ManagedPreferenceEnum {
    Qwerty(R.string.echo_keyboard_layout_qwerty),
    T9(R.string.echo_keyboard_layout_t9);
}
