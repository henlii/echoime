/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2025 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.input.bar.ui

import android.content.Context
import android.graphics.Typeface
import android.view.View
import androidx.annotation.DrawableRes
import androidx.core.view.isVisible
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.theme.Theme
import org.fcitx.fcitx5.android.echoime.ui.EchoToolbarCatalog
import org.fcitx.fcitx5.android.utils.alpha
import splitties.dimensions.dp
import splitties.views.dsl.constraintlayout.after
import splitties.views.dsl.constraintlayout.bottomOfParent
import splitties.views.dsl.constraintlayout.centerHorizontally
import splitties.views.dsl.constraintlayout.centerVertically
import splitties.views.dsl.constraintlayout.constraintLayout
import splitties.views.dsl.constraintlayout.endOfParent
import splitties.views.dsl.constraintlayout.lParams
import splitties.views.dsl.constraintlayout.matchConstraints
import splitties.views.dsl.constraintlayout.startOfParent
import splitties.views.dsl.constraintlayout.topOfParent
import splitties.views.dsl.core.Ui
import splitties.views.dsl.core.add
import splitties.views.dsl.core.textView
import splitties.views.dsl.core.wrapContent
import splitties.views.gravityVerticalCenter

class TitleUi(override val ctx: Context, private val theme: Theme) : Ui {

    private val backButton = ToolButton(ctx, R.drawable.ic_baseline_arrow_back_24, theme).apply {
        contentDescription = ctx.getString(R.string.back_to_keyboard)
    }

    private val titleText = textView {
        typeface = Typeface.defaultFromStyle(Typeface.BOLD)
        setTextColor(theme.altKeyTextColor)
        gravity = gravityVerticalCenter
        textSize = 16f
    }

    private var extension: View? = null

    override val root = constraintLayout {
        add(backButton, lParams(dp(30), dp(30)) {
            topOfParent()
            startOfParent(dp(6))
            bottomOfParent()
        })
        add(titleText, lParams(wrapContent, dp(40)) {
            topOfParent()
            after(backButton, dp(8))
            bottomOfParent()
        })
    }

    fun setReturnButtonIcon(@DrawableRes icon: Int, asCapsule: Boolean = false) {
        backButton.setIcon(icon)
        if (asCapsule) {
            val accent = theme.accentKeyBackgroundColor
            backButton.setIconTint(accent)
            backButton.background = EchoToolbarCatalog.createCapsuleBackground(
                ctx,
                fillColor = EchoToolbarCatalog.blendColor(
                    theme.keyBackgroundColor,
                    accent,
                    if (theme.isDark) 0.18f else 0.10f
                ),
                strokeColor = accent.alpha(0.35f),
                rippleColor = theme.keyPressHighlightColor
            )
            backButton.contentDescription = ctx.getString(R.string.echo_toolbar_collapse)
        } else {
            backButton.setIconTint(theme.altKeyTextColor)
            backButton.setPressHighlightColor(theme.keyPressHighlightColor)
            backButton.contentDescription = ctx.getString(R.string.back_to_keyboard)
        }
    }

    fun setReturnButtonOnClickListener(block: () -> Unit) {
        backButton.setOnClickListener {
            block()
        }
    }

    fun setTitle(title: String) {
        titleText.text = title
    }

    fun addExtension(view: View, showTitle: Boolean) {
        if (extension != null) {
            throw IllegalStateException("TitleBar extension is already present")
        }
        backButton.isVisible = showTitle
        titleText.isVisible = showTitle
        extension = view
        root.run {
            add(view, lParams(matchConstraints, dp(40)) {
                centerVertically()
                if (showTitle) {
                    endOfParent(dp(5))
                } else {
                    centerHorizontally()
                }
            })
        }
    }

    fun removeExtension() {
        extension?.let {
            root.removeView(it)
            extension = null
        }
    }
}
