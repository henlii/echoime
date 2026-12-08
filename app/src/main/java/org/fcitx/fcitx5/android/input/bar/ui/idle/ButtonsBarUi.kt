/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2026 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.input.bar.ui.idle

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Typeface
import android.view.Gravity
import android.view.View
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import org.fcitx.fcitx5.android.data.theme.Theme
import org.fcitx.fcitx5.android.echoime.ui.EchoToolbarCatalog
import org.fcitx.fcitx5.android.utils.alpha
import splitties.dimensions.dp
import splitties.views.dsl.core.Ui

class ButtonsBarUi(override val ctx: Context, private val theme: Theme) : Ui {

    private val container = LinearLayout(ctx).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        setPadding(ctx.dp(2), 0, ctx.dp(2), 0)
    }

    override val root = HorizontalScrollView(ctx).apply {
        isHorizontalScrollBarEnabled = false
        overScrollMode = View.OVER_SCROLL_IF_CONTENT_SCROLLS
        isFillViewport = false
        addView(
            container,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.MATCH_PARENT
            )
        )
    }

    fun updateItems(
        items: List<EchoToolbarCatalog.ToolbarItem>,
        showLabels: Boolean = false,
        onClick: (EchoToolbarCatalog.ToolbarItem, View) -> Unit,
        onLongClick: ((EchoToolbarCatalog.ToolbarItem, View) -> Boolean)? = null
    ) {
        container.removeAllViews()
        val pillHeight = ctx.dp(28)
        val hMargin = ctx.dp(3)
        items.forEach { item ->
            val pill = createCapsulePill(item, showLabels, onClick, onLongClick)
            val lp = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                pillHeight
            ).apply {
                marginStart = hMargin
                marginEnd = hMargin
            }
            container.addView(pill, lp)
        }
    }

    private fun createCapsulePill(
        item: EchoToolbarCatalog.ToolbarItem,
        showLabels: Boolean,
        onClick: (EchoToolbarCatalog.ToolbarItem, View) -> Unit,
        onLongClick: ((EchoToolbarCatalog.ToolbarItem, View) -> Boolean)?
    ): View {
        val fillColor = if (item.active) theme.genericActiveBackgroundColor else theme.keyBackgroundColor
        val iconColor = if (item.active) theme.genericActiveForegroundColor else theme.keyTextColor
        val textColor = if (item.active) theme.genericActiveForegroundColor else theme.keyTextColor
        val strokeColor = if (item.active) theme.genericActiveBackgroundColor else theme.dividerColor
        val iconOnly = !showLabels && item.icon != 0

        return LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            isClickable = true
            isFocusable = true
            contentDescription = item.label
            val hPad = if (iconOnly) ctx.dp(10) else ctx.dp(9)
            setPadding(hPad, 0, hPad, 0)
            background = EchoToolbarCatalog.createCapsuleBackground(
                ctx,
                fillColor = fillColor,
                strokeColor = strokeColor,
                rippleColor = theme.keyPressHighlightColor
            )
            if (item.icon != 0) {
                val iconSize = if (iconOnly) ctx.dp(18) else ctx.dp(15)
                val iconView = ImageView(ctx).apply {
                    setImageResource(item.icon)
                    imageTintList = ColorStateList.valueOf(iconColor)
                    scaleType = ImageView.ScaleType.FIT_CENTER
                }
                addView(
                    iconView,
                    LinearLayout.LayoutParams(iconSize, iconSize).apply {
                        marginEnd = if (iconOnly) 0 else ctx.dp(4)
                    }
                )
            }
            if (!iconOnly) {
                val labelView = TextView(ctx).apply {
                    text = item.label
                    textSize = 11.5f
                    maxLines = 1
                    setTextColor(textColor)
                    setTypeface(typeface, if (item.active) Typeface.BOLD else Typeface.NORMAL)
                }
                addView(labelView)
            }
            setOnClickListener { v -> onClick(item, v) }
            if (onLongClick != null) {
                setOnLongClickListener { v -> onLongClick(item, v) }
            }
        }
    }
}
