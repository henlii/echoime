/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2024 Fcitx5 for Android Contributors
 */

package org.fcitx.fcitx5.android.ui.main.settings.behavior

import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.prefs.ManagedPreferenceFragment
import org.fcitx.fcitx5.android.echoime.ui.EchoHelpCatalog

class CandidatesSettingsFragment : ManagedPreferenceFragment(AppPrefs.getInstance().candidates) {
    override fun sectionHelp() = EchoHelpCatalog.CANDIDATES
}
