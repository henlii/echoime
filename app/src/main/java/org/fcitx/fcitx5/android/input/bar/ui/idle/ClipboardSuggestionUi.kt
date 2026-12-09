/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2026 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.input.bar.ui.idle

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.annotation.DrawableRes
import androidx.core.graphics.ColorUtils
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.theme.Theme
import org.fcitx.fcitx5.android.echoime.ui.EchoToolbarCatalog
import splitties.dimensions.dp
import splitties.resources.drawable
import splitties.views.dsl.core.Ui

class ClipboardSuggestionUi(override val ctx: Context, private val theme: Theme) : Ui {

    private val icon = ImageView(ctx).apply {
        scaleType = ImageView.ScaleType.FIT_CENTER
        setImageDrawable(ctx.drawable(R.drawable.ic_clipboard)?.mutate()?.apply {
            setTint(theme.keyTextColor)
        })
    }

    val text = TextView(ctx).apply {
        isSingleLine = true
        textSize = 12f
        maxWidth = ctx.dp(92)
        ellipsize = TextUtils.TruncateAt.END
        setTextColor(theme.keyTextColor)
    }

    fun setIcon(@DrawableRes res: Int) {
        icon.setImageDrawable(ctx.drawable(res)?.mutate()?.apply {
            setTint(theme.keyTextColor)
        })
    }

    val suggestionView = LinearLayout(ctx).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        isClickable = true
        isFocusable = true
        setPadding(ctx.dp(8), 0, ctx.dp(4), 0)
        val mask = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadii = floatArrayOf(
                ctx.dp(14f), ctx.dp(14f),
                0f, 0f,
                0f, 0f,
                ctx.dp(14f), ctx.dp(14f)
            )
            setColor(0xFFFFFFFF.toInt())
        }
        background = RippleDrawable(
            ColorStateList.valueOf(theme.keyPressHighlightColor),
            null,
            mask
        )
        addView(
            icon,
            LinearLayout.LayoutParams(ctx.dp(15), ctx.dp(15)).apply {
                marginEnd = ctx.dp(4)
            }
        )
        addView(
            text,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT
            )
        )
    }

    private val divider = View(ctx).apply {
        setBackgroundColor(ColorUtils.setAlphaComponent(theme.keyTextColor, 0x22))
    }

    val closeButton = ImageView(ctx).apply {
        isClickable = true
        isFocusable = true
        scaleType = ImageView.ScaleType.CENTER_INSIDE
        contentDescription = ctx.getString(R.string.echo_dismiss_predictions)
        setImageDrawable(ctx.drawable(R.drawable.ic_baseline_close_24)?.mutate()?.apply {
            setTint(theme.candidateCommentColor)
        })
        setPadding(ctx.dp(4), ctx.dp(6), ctx.dp(6), ctx.dp(6))
        val mask = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadii = floatArrayOf(
                0f, 0f,
                ctx.dp(14f), ctx.dp(14f),
                ctx.dp(14f), ctx.dp(14f),
                0f, 0f
            )
            setColor(0xFFFFFFFF.toInt())
        }
        background = RippleDrawable(
            ColorStateList.valueOf(theme.keyPressHighlightColor),
            null,
            mask
        )
    }

    override val root = LinearLayout(ctx).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        visibility = View.GONE
        background = EchoToolbarCatalog.createCapsuleBackground(
            ctx,
            fillColor = theme.keyBackgroundColor,
            strokeColor = theme.dividerColor,
            rippleColor = 0x00000000
        )
        addView(
            suggestionView,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.MATCH_PARENT
            )
        )
        addView(
            divider,
            LinearLayout.LayoutParams(ctx.dp(1), ctx.dp(14))
        )
        addView(
            closeButton,
            LinearLayout.LayoutParams(ctx.dp(26), LinearLayout.LayoutParams.MATCH_PARENT)
        )
    }
}
