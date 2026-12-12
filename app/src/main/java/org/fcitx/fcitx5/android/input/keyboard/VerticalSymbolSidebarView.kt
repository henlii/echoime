/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.input.keyboard

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Outline
import android.graphics.Typeface
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.Drawable
import android.graphics.drawable.RippleDrawable
import android.graphics.drawable.StateListDrawable
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewOutlineProvider
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.fcitx.fcitx5.android.data.InputFeedbacks
import org.fcitx.fcitx5.android.data.theme.Theme
import org.fcitx.fcitx5.android.data.theme.ThemeManager
import splitties.dimensions.dp
import splitties.views.dsl.core.add
import splitties.views.dsl.core.lParams
import splitties.views.dsl.core.matchParent
import splitties.views.dsl.core.wrapContent

/**
 * 微信风左侧 3 行高竖向滚动符号/音节栏（供数字键盘与九宫格键盘共用）。
 * 3 行高内正好等高展示 4 个条目，之间带 1px 细分隔线，支持上下顺滑滚动。
 */
@SuppressLint("ViewConstructor")
class VerticalSymbolSidebarView(
    context: Context,
    private val theme: Theme
) : FrameLayout(context) {

    private val bordered: Boolean
    private val borderStroke: Boolean
    private val rippled: Boolean
    private val radius: Float
    private val hMargin: Int
    private val vMargin: Int

    private val cardContainer: FrameLayout
    private val scrollView: ScrollView
    private val listLayout: LinearLayout

    private var currentItems: List<String> = emptyList()
    private var currentSyllableMode: Boolean = false
    private var currentOnClick: ((String) -> Unit)? = null
    private var itemViews: List<TextView> = emptyList()
    private var lastCardHeight: Int = 0

    init {
        val prefs = ThemeManager.prefs
        bordered = prefs.keyBorder.getValue()
        borderStroke = prefs.keyBorderStroke.getValue()
        rippled = prefs.keyRippleEffect.getValue()
        radius = dp(prefs.keyRadius.getValue().toFloat())
        val landscape = resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE
        val hMarginPref =
            if (landscape) prefs.keyHorizontalMarginLandscape else prefs.keyHorizontalMargin
        val vMarginPref =
            if (landscape) prefs.keyVerticalMarginLandscape else prefs.keyVerticalMargin
        hMargin = dp(hMarginPref.getValue())
        vMargin = dp(vMarginPref.getValue())

        if (bordered) {
            val borderOrShadowWidth = dp(1)
            background = if (borderStroke) {
                borderedKeyBackgroundDrawable(
                    theme.altKeyBackgroundColor, theme.keyShadowColor,
                    radius, borderOrShadowWidth, hMargin, vMargin
                )
            } else {
                shadowedKeyBackgroundDrawable(
                    theme.altKeyBackgroundColor, theme.keyShadowColor,
                    radius, borderOrShadowWidth, hMargin, vMargin
                )
            }
        } else {
            background = insetRadiusDrawable(hMargin, vMargin, radius, theme.altKeyBackgroundColor)
        }
        setPadding(hMargin, vMargin, hMargin, vMargin)

        listLayout = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
        }

        scrollView = ScrollView(context).apply {
            isVerticalScrollBarEnabled = false
            overScrollMode = View.OVER_SCROLL_NEVER
            isFillViewport = true
            add(listLayout, lParams(matchParent, wrapContent))
        }

        cardContainer = FrameLayout(context).apply {
            clipToOutline = true
            outlineProvider = object : ViewOutlineProvider() {
                override fun getOutline(view: View, outline: Outline) {
                    outline.setRoundRect(0, 0, view.width, view.height, radius)
                }
            }
            add(scrollView, lParams(matchParent, matchParent))
        }

        add(cardContainer, lParams(matchParent, matchParent))
    }

    fun setItems(
        items: List<String>,
        isSyllableMode: Boolean = false,
        onItemClick: (String) -> Unit
    ) {
        if (items == currentItems && isSyllableMode == currentSyllableMode) {
            currentOnClick = onItemClick
            return
        }
        currentItems = items
        currentSyllableMode = isSyllableMode
        currentOnClick = onItemClick
        rebuildList()
        scrollView.scrollTo(0, 0)
    }

    private fun rebuildList() {
        listLayout.removeAllViews()
        val created = ArrayList<TextView>(currentItems.size)
        val itemHeight = computeItemHeight()
        val textSizeDp = if (currentSyllableMode) 15.5f else 19f
        val dividerHeight = 1

        currentItems.forEachIndexed { index, label ->
            if (index > 0) {
                val divider = View(context).apply {
                    setBackgroundColor(theme.dividerColor)
                }
                listLayout.addView(divider, LinearLayout.LayoutParams(matchParent, dividerHeight))
            }
            val tv = TextView(context).apply {
                text = label
                gravity = Gravity.CENTER
                includeFontPadding = false
                maxLines = 1
                setTextSize(TypedValue.COMPLEX_UNIT_DIP, textSizeDp)
                setTypeface(typeface, Typeface.NORMAL)
                setTextColor(theme.altKeyTextColor)
                isClickable = true
                isFocusable = false
                background = createItemHighlight()
                setOnClickListener { v ->
                    InputFeedbacks.hapticFeedback(v)
                    InputFeedbacks.soundEffect(InputFeedbacks.SoundEffect.Standard)
                    currentOnClick?.invoke(label)
                }
            }
            listLayout.addView(tv, LinearLayout.LayoutParams(matchParent, itemHeight))
            created.add(tv)
        }
        itemViews = created
    }

    private fun createItemHighlight(): Drawable = if (rippled) {
        RippleDrawable(
            ColorStateList.valueOf(theme.keyPressHighlightColor),
            null,
            ColorDrawable(Color.WHITE)
        )
    } else {
        StateListDrawable().apply {
            addState(
                intArrayOf(android.R.attr.state_pressed),
                ColorDrawable(theme.keyPressHighlightColor)
            )
        }
    }

    private fun computeItemHeight(): Int {
        val h = lastCardHeight
        return if (h > 0) ((h - 3) / 4).coerceAtLeast(dp(28)) else dp(40)
    }

    private fun applyItemHeights(innerH: Int) {
        if (innerH <= 0 || innerH == lastCardHeight) return
        lastCardHeight = innerH
        val itemH = computeItemHeight()
        itemViews.forEach { tv ->
            val lp = tv.layoutParams
            if (lp != null && lp.height != itemH) {
                lp.height = itemH
                tv.layoutParams = lp
            }
        }
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val mode = MeasureSpec.getMode(heightMeasureSpec)
        val size = MeasureSpec.getSize(heightMeasureSpec)
        if (mode != MeasureSpec.UNSPECIFIED && size > 0) {
            val innerH = (size - paddingTop - paddingBottom).coerceAtLeast(0)
            applyItemHeights(innerH)
        }
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        val innerH = (h - paddingTop - paddingBottom).coerceAtLeast(0)
        if (innerH != lastCardHeight && innerH > 0) {
            applyItemHeights(innerH)
            post { requestLayout() }
        }
    }
}
