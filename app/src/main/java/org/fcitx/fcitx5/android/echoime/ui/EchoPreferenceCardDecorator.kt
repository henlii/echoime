/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.RectF
import android.view.View
import androidx.core.content.ContextCompat
import androidx.preference.PreferenceCategory
import androidx.preference.PreferenceGroupAdapter
import androidx.recyclerview.widget.RecyclerView
import org.fcitx.fcitx5.android.R
import splitties.dimensions.dp

/**
 * 统一的设置页分组圆角卡片装饰器：
 * 在每个 PreferenceCategory 下方的连续配置项背后绘制 14dp 圆角卡片、1dp 浅边框与 16dp 缩进分隔线，
 * 不覆盖子项原有的 selectableItemBackground 波纹效果，也不受 ViewHolder 复用干扰。
 */
class EchoPreferenceCardDecorator(context: Context) : RecyclerView.ItemDecoration() {

    private val sideInset = context.dp(14)
    private val cornerRadius = context.dp(16f)
    private val dividerInsetNoIcon = context.dp(16f)
    private val dividerInsetWithIcon = context.dp(66f)
    private val categoryTopGap = context.dp(8)
    private val cardBottomGap = context.dp(10)

    private val surfacePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = ContextCompat.getColor(context, R.color.echo_surface)
    }

    private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = context.dp(1f)
        color = ContextCompat.getColor(context, R.color.echo_border)
    }

    private val dividerPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = ContextCompat.getColor(context, R.color.echo_divider)
    }

    private val rectF = RectF()
    private val path = Path()
    private val radii = FloatArray(8)

    override fun getItemOffsets(
        outRect: Rect,
        view: View,
        parent: RecyclerView,
        state: RecyclerView.State
    ) {
        val pos = parent.getChildAdapterPosition(view)
        if (pos == RecyclerView.NO_POSITION) return
        val adapter = parent.adapter
        val itemCount = adapter?.itemCount ?: 0

        outRect.left = sideInset
        outRect.right = sideInset

        val isCat = isCategoryPosition(adapter, pos)
        val isStandalone = isStandaloneCardPosition(adapter, pos)
        if (isStandalone) {
            outRect.top = view.context.dp(6)
            outRect.bottom = view.context.dp(6)
        } else if (isCat) {
            outRect.top = if (pos == 0) contextDpTopFirst(view.context) else categoryTopGap
            outRect.bottom = 0
        } else {
            val isFirst = pos == 0 || isNonCardPosition(adapter, pos - 1)
            val isLast = pos == itemCount - 1 || isNonCardPosition(adapter, pos + 1)
            outRect.top = if (pos == 0) contextDpTopFirst(view.context) else 0
            outRect.bottom = if (isLast) cardBottomGap else 0
            if (isFirst && pos > 0 && isNonCardPosition(adapter, pos - 1)) {
                outRect.top = 0
            }
        }
    }

    override fun onDraw(canvas: Canvas, parent: RecyclerView, state: RecyclerView.State) {
        val adapter = parent.adapter ?: return
        val itemCount = adapter.itemCount
        if (itemCount == 0) return

        val left = parent.paddingLeft + sideInset.toFloat()
        val right = parent.width - parent.paddingRight - sideInset.toFloat()
        if (right <= left) return

        var i = 0
        val childCount = parent.childCount
        while (i < childCount) {
            val child = parent.getChildAt(i)
            val pos = parent.getChildAdapterPosition(child)
            if (pos == RecyclerView.NO_POSITION || isNonCardPosition(adapter, pos)) {
                i++
                continue
            }

            // 合并同一卡片内所有当前可见的连续配置项
            val startPos = pos
            val top = child.top.toFloat() + child.translationY
            var endIdx = i
            var endPos = pos
            var bottom = child.bottom.toFloat() + child.translationY

            while (endIdx + 1 < childCount) {
                val nextChild = parent.getChildAt(endIdx + 1)
                val nextPos = parent.getChildAdapterPosition(nextChild)
                if (nextPos == endPos + 1 && !isNonCardPosition(adapter, nextPos)) {
                    endIdx++
                    endPos = nextPos
                    bottom = nextChild.bottom.toFloat() + nextChild.translationY
                } else {
                    break
                }
            }

            val roundTop = startPos == 0 || isNonCardPosition(adapter, startPos - 1)
            val roundBottom = endPos == itemCount - 1 || isNonCardPosition(adapter, endPos + 1)

            val topR = if (roundTop) cornerRadius else 0f
            val botR = if (roundBottom) cornerRadius else 0f
            radii[0] = topR; radii[1] = topR
            radii[2] = topR; radii[3] = topR
            radii[4] = botR; radii[5] = botR
            radii[6] = botR; radii[7] = botR

            rectF.set(left, top, right, bottom)
            path.reset()
            path.addRoundRect(rectF, radii, Path.Direction.CW)
            canvas.drawPath(path, surfacePaint)
            canvas.drawPath(path, borderPaint)

            // 卡片内部条目间绘制智能缩进细分隔线（有图标时对齐标题左边缘）
            for (k in i until endIdx) {
                val cur = parent.getChildAt(k)
                val iconView = cur.findViewById<View>(android.R.id.icon)
                val leftInset = if (iconView != null && iconView.visibility == View.VISIBLE) {
                    dividerInsetWithIcon
                } else {
                    dividerInsetNoIcon
                }
                val lineY = cur.bottom.toFloat() + cur.translationY
                canvas.drawRect(
                    left + leftInset,
                    lineY - 1f,
                    right - dividerInsetNoIcon,
                    lineY,
                    dividerPaint
                )
            }

            i = endIdx + 1
        }
    }

    private fun contextDpTopFirst(context: Context): Int = context.dp(8)

    @SuppressLint("RestrictedApi")
    private fun isCategoryPosition(adapter: RecyclerView.Adapter<*>?, position: Int): Boolean {
        if (adapter !is PreferenceGroupAdapter) return false
        if (position < 0 || position >= adapter.itemCount) return false
        return adapter.getItem(position) is PreferenceCategory
    }

    @SuppressLint("RestrictedApi")
    private fun isStandaloneCardPosition(adapter: RecyclerView.Adapter<*>?, position: Int): Boolean {
        if (adapter !is PreferenceGroupAdapter) return false
        if (position < 0 || position >= adapter.itemCount) return false
        return adapter.getItem(position) is EchoHomeHeroPreference
    }

    private fun isNonCardPosition(adapter: RecyclerView.Adapter<*>?, position: Int): Boolean {
        return isCategoryPosition(adapter, position) || isStandaloneCardPosition(adapter, position)
    }
}
