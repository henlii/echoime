/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2023 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.ui.common

import android.os.Bundle
import android.view.LayoutInflater
import android.view.Menu
import android.view.MenuInflater
import android.view.MenuItem
import android.view.View
import android.view.ViewGroup
import androidx.annotation.CallSuper
import androidx.core.content.ContextCompat
import androidx.core.graphics.drawable.DrawableCompat
import androidx.core.view.MenuItemCompat
import androidx.core.view.MenuProvider
import androidx.lifecycle.Lifecycle
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.echoime.ui.EchoHelpDialog
import org.fcitx.fcitx5.android.echoime.ui.EchoHelpSection
import org.fcitx.fcitx5.android.echoime.ui.EchoPreferenceCardDecorator
import org.fcitx.fcitx5.android.ui.main.modified.MyPreferenceFragment
import org.fcitx.fcitx5.android.utils.applyNavBarInsetsBottomPadding
import splitties.dimensions.dp

abstract class PaddingPreferenceFragment : MyPreferenceFragment() {

    protected open fun sectionHelp(): EchoHelpSection? = null

    @CallSuper
    override fun onCreateView(
        inflater: LayoutInflater,
        container: ViewGroup?,
        savedInstanceState: Bundle?
    ) = super.onCreateView(inflater, container, savedInstanceState).apply {
        listView.applyNavBarInsetsBottomPadding()
    }

    @CallSuper
    override fun onViewCreated(view: View, savedInstanceState: Bundle?) {
        super.onViewCreated(view, savedInstanceState)
        setDivider(null)
        setDividerHeight(0)
        val hasDecorator = (0 until listView.itemDecorationCount).any {
            listView.getItemDecorationAt(it) is EchoPreferenceCardDecorator
        }
        if (!hasDecorator) {
            listView.addItemDecoration(EchoPreferenceCardDecorator(requireContext()))
        }
        listView.clipToPadding = false
        listView.setPadding(
            listView.paddingLeft,
            requireContext().dp(4),
            listView.paddingRight,
            listView.paddingBottom
        )

        val help = sectionHelp() ?: return
        requireActivity().addMenuProvider(
            object : MenuProvider {
                override fun onCreateMenu(menu: Menu, menuInflater: MenuInflater) {
                    val item = menu.add(R.string.echo_section_help_desc)
                    val icon = ContextCompat.getDrawable(
                        requireContext(),
                        R.drawable.ic_echo_help_exclamation_24
                    )?.mutate()
                    if (icon != null) {
                        DrawableCompat.setTint(
                            icon,
                            ContextCompat.getColor(requireContext(), R.color.echo_brand)
                        )
                        item.icon = icon
                    }
                    item.setShowAsAction(MenuItem.SHOW_AS_ACTION_ALWAYS)
                    MenuItemCompat.setContentDescription(
                        item,
                        getString(R.string.echo_section_help_desc)
                    )
                    item.setOnMenuItemClickListener {
                        EchoHelpDialog.show(requireContext(), help)
                        true
                    }
                }

                override fun onMenuItemSelected(menuItem: MenuItem): Boolean = false
            },
            viewLifecycleOwner,
            Lifecycle.State.STARTED
        )
    }
}