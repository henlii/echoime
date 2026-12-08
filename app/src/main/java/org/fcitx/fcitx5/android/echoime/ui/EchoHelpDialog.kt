/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.content.Context
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.view.Gravity
import android.view.ViewGroup
import android.widget.Button
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.annotation.DrawableRes
import androidx.appcompat.app.AlertDialog
import androidx.core.content.ContextCompat
import org.fcitx.fcitx5.android.R
import splitties.dimensions.dp

data class EchoHelpItem(
    val title: String,
    val detail: String,
    val badge: String? = null
)

data class EchoHelpSection(
    val title: String,
    val subtitle: String,
    @DrawableRes val illustrationRes: Int,
    val items: List<EchoHelpItem>
)

/**
 * 分块选项图文说明弹窗：
 * 展示高清晰日夜自适应矢量配图与逐项大白话说明，点击底部绿色按钮关闭。
 */
object EchoHelpDialog {

    fun show(context: Context, section: EchoHelpSection): AlertDialog {
        val textPrimary = ContextCompat.getColor(context, R.color.echo_text_primary)
        val textSecondary = ContextCompat.getColor(context, R.color.echo_text_secondary)
        val accent = ContextCompat.getColor(context, R.color.echo_brand)
        val accentSoft = ContextCompat.getColor(context, R.color.echo_brand_soft)
        val surfaceMuted = ContextCompat.getColor(context, R.color.echo_surface_subtle)
        val border = ContextCompat.getColor(context, R.color.echo_border)
        val illusBg = ContextCompat.getColor(context, R.color.echo_illus_bg)

        val root = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(context.dp(20), context.dp(20), context.dp(20), context.dp(18))
        }

        // 顶栏：圆形 ! 徽章 + 标题与副标题
        val header = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, 0, 0, context.dp(14))
        }
        val badgeIcon = ImageView(context).apply {
            setImageResource(R.drawable.ic_echo_help_exclamation_24)
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(accentSoft)
            }
            setPadding(context.dp(7), context.dp(7), context.dp(7), context.dp(7))
            scaleType = ImageView.ScaleType.FIT_CENTER
        }
        header.addView(
            badgeIcon,
            LinearLayout.LayoutParams(context.dp(36), context.dp(36)).apply {
                marginEnd = context.dp(12)
            }
        )
        val titleCol = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
        }
        titleCol.addView(TextView(context).apply {
            text = section.title
            textSize = 18f
            setTypeface(null, Typeface.BOLD)
            setTextColor(textPrimary)
        })
        titleCol.addView(TextView(context).apply {
            text = section.subtitle
            textSize = 13f
            setTextColor(textSecondary)
            setPadding(0, context.dp(2), 0, 0)
        })
        header.addView(
            titleCol,
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        )
        root.addView(header)

        // 中部可滚动区：矢量配图 + 逐条说明卡片
        val maxScrollHeight = (context.resources.displayMetrics.heightPixels * 0.60f).toInt()
        val scrollBody = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
        }

        val illusFrame = FrameLayout(context).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.RECTANGLE
                cornerRadius = context.dp(14f)
                setColor(illusBg)
                setStroke(context.dp(1), border)
            }
            setPadding(context.dp(12), context.dp(12), context.dp(12), context.dp(12))
        }
        val illusImage = ImageView(context).apply {
            setImageResource(section.illustrationRes)
            scaleType = ImageView.ScaleType.FIT_CENTER
            adjustViewBounds = true
            contentDescription = section.title
        }
        illusFrame.addView(
            illusImage,
            FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, context.dp(144))
        )
        scrollBody.addView(
            illusFrame,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            ).apply {
                bottomMargin = context.dp(14)
            }
        )

        section.items.forEachIndexed { index, item ->
            val card = LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                background = GradientDrawable().apply {
                    shape = GradientDrawable.RECTANGLE
                    cornerRadius = context.dp(12f)
                    setColor(surfaceMuted)
                    setStroke(context.dp(1), border)
                }
                setPadding(context.dp(14), context.dp(11), context.dp(14), context.dp(11))
            }

            val row = LinearLayout(context).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
            }
            val dot = FrameLayout(context).apply {
                background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(accent)
                }
            }
            row.addView(
                dot,
                LinearLayout.LayoutParams(context.dp(7), context.dp(7)).apply {
                    marginEnd = context.dp(8)
                }
            )
            row.addView(
                TextView(context).apply {
                    text = item.title
                    textSize = 14.5f
                    setTypeface(null, Typeface.BOLD)
                    setTextColor(textPrimary)
                },
                LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
            )
            if (!item.badge.isNullOrBlank()) {
                row.addView(
                    TextView(context).apply {
                        text = item.badge
                        textSize = 11f
                        setTypeface(null, Typeface.BOLD)
                        setTextColor(accent)
                        background = GradientDrawable().apply {
                            shape = GradientDrawable.RECTANGLE
                            cornerRadius = context.dp(8f)
                            setColor(accentSoft)
                        }
                        setPadding(context.dp(7), context.dp(2), context.dp(7), context.dp(2))
                    },
                    LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.WRAP_CONTENT,
                        ViewGroup.LayoutParams.WRAP_CONTENT
                    ).apply {
                        marginStart = context.dp(6)
                    }
                )
            }
            card.addView(row)

            card.addView(
                TextView(context).apply {
                    text = item.detail
                    textSize = 13.5f
                    setTextColor(textSecondary)
                    setLineSpacing(0f, 1.32f)
                    setPadding(context.dp(15), context.dp(4), 0, 0)
                }
            )

            scrollBody.addView(
                card,
                LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply {
                    if (index < section.items.lastIndex) {
                        bottomMargin = context.dp(8)
                    }
                }
            )
        }

        val scrollView = ScrollView(context).apply {
            isVerticalScrollBarEnabled = true
            overScrollMode = ScrollView.OVER_SCROLL_IF_CONTENT_SCROLLS
            addView(scrollBody)
        }
        root.addView(
            scrollView,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f).apply {
                bottomMargin = context.dp(14)
            }
        )

        var dialogRef: AlertDialog? = null
        val okButton = Button(context).apply {
            setText(R.string.echo_help_got_it)
            textSize = 15f
            isAllCaps = false
            setTypeface(null, Typeface.BOLD)
            setTextColor(android.graphics.Color.WHITE)
            setBackgroundResource(R.drawable.bg_echo_primary_button)
            stateListAnimator = null
            setOnClickListener { dialogRef?.dismiss() }
        }
        root.addView(
            okButton,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, context.dp(44))
        )

        val dialog = AlertDialog.Builder(context, R.style.Theme_EchoAlertDialog)
            .setView(root)
            .create()
        dialogRef = dialog
        dialog.show()
        dialog.window?.apply {
            setBackgroundDrawableResource(R.drawable.bg_echo_dialog)
            val targetWidth = (context.resources.displayMetrics.widthPixels * 0.90f).toInt()
            setLayout(targetWidth, ViewGroup.LayoutParams.WRAP_CONTENT)
        }
        scrollView.post {
            if (scrollView.height > maxScrollHeight) {
                val lp = scrollView.layoutParams
                lp.height = maxScrollHeight
                if (lp is LinearLayout.LayoutParams) {
                    lp.weight = 0f
                }
                scrollView.layoutParams = lp
            }
        }
        return dialog
    }
}
