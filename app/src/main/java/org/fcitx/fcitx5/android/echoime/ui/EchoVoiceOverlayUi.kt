/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import androidx.core.content.ContextCompat
import org.fcitx.fcitx5.android.R
import splitties.dimensions.dp

/**
 * 键盘区内嵌语音录音浮层：
 * 关键设计：isClickable = false / isFocusable = false，绝不拦截触摸事件，
 * 确保手指按住空格键期间的移动（上滑取消）与松手（自动转文字）稳定送达空格键。
 */
class EchoVoiceOverlayUi(private val context: Context) {

    private val brandGreen = ContextCompat.getColor(context, R.color.echo_brand)
    private val cancelRed = Color.parseColor("#EF4444")
    private val surfaceColor = ContextCompat.getColor(context, R.color.echo_surface)
    private val borderColor = ContextCompat.getColor(context, R.color.echo_border)
    private val textPrimary = ContextCompat.getColor(context, R.color.echo_text_primary)
    private val textSecondary = ContextCompat.getColor(context, R.color.echo_text_secondary)

    private val cardBg = GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = context.dp(18f)
        setColor(surfaceColor)
        setStroke(context.dp(1), borderColor)
    }

    private val waveformView = WaveformBarsView(context, brandGreen)

    private val titleView = TextView(context).apply {
        textSize = 15f
        setTypeface(null, Typeface.BOLD)
        setTextColor(textPrimary)
        gravity = Gravity.CENTER
    }

    private val hintView = TextView(context).apply {
        textSize = 12.5f
        setTextColor(textSecondary)
        gravity = Gravity.CENTER
        setPadding(0, context.dp(4), 0, 0)
    }

    private val previewView = TextView(context).apply {
        textSize = 13.5f
        setTextColor(textPrimary)
        gravity = Gravity.CENTER
        maxLines = 2
        ellipsize = TextUtils.TruncateAt.START
        maxWidth = context.dp(260)
        setPadding(0, context.dp(6), 0, 0)
        visibility = View.GONE
    }

    private val card = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER_HORIZONTAL
        background = cardBg
        elevation = context.dp(8f)
        setPadding(context.dp(22), context.dp(16), context.dp(22), context.dp(16))
        addView(
            waveformView,
            LinearLayout.LayoutParams(context.dp(136), context.dp(34)).apply {
                bottomMargin = context.dp(10)
            }
        )
        addView(titleView)
        addView(hintView)
        addView(previewView)
    }

    val root: FrameLayout = FrameLayout(context).apply {
        visibility = View.GONE
        isClickable = false
        isFocusable = false
        setBackgroundColor(Color.parseColor("#44000000"))
        addView(
            card,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.CENTER
            )
        )
    }

    fun showRecording(elapsedMs: Long, inCancelZone: Boolean) {
        root.visibility = View.VISIBLE
        val sec = (elapsedMs / 1000L).toInt()
        val timeStr = String.format("%02d:%02d", sec / 60, sec % 60)
        if (inCancelZone) {
            cardBg.setStroke(context.dp(2), cancelRed)
            waveformView.setBarColor(cancelRed)
            titleView.setTextColor(cancelRed)
            titleView.text = context.getString(R.string.echo_voice_cancel_hint)
            hintView.text = timeStr
        } else {
            cardBg.setStroke(context.dp(1), borderColor)
            waveformView.setBarColor(brandGreen)
            titleView.setTextColor(textPrimary)
            titleView.text = context.getString(R.string.echo_voice_recording_title, timeStr)
            hintView.text = context.getString(R.string.echo_voice_hold_hint)
        }
        waveformView.visibility = View.VISIBLE
    }

    fun updateAmplitude(level: Float, elapsedMs: Long, inCancelZone: Boolean) {
        waveformView.pushLevel(level)
        showRecording(elapsedMs, inCancelZone)
    }

    fun updateLivePreview(text: String) {
        if (text.isBlank()) {
            previewView.text = ""
            previewView.visibility = View.GONE
        } else {
            previewView.text = text
            previewView.visibility = View.VISIBLE
        }
    }

    fun showProcessing(message: String) {
        root.visibility = View.VISIBLE
        cardBg.setStroke(context.dp(1), brandGreen)
        waveformView.visibility = View.GONE
        titleView.setTextColor(brandGreen)
        titleView.text = message
        hintView.text = ""
        previewView.text = ""
        previewView.visibility = View.GONE
    }

    fun showMessage(message: String) {
        root.visibility = View.VISIBLE
        cardBg.setStroke(context.dp(1), borderColor)
        waveformView.visibility = View.GONE
        titleView.setTextColor(textPrimary)
        titleView.text = message
        hintView.text = ""
        previewView.text = ""
        previewView.visibility = View.GONE
    }

    fun hide() {
        root.visibility = View.GONE
        waveformView.reset()
        previewView.text = ""
        previewView.visibility = View.GONE
    }

    private class WaveformBarsView(ctx: Context, initialColor: Int) : View(ctx) {
        private val barCount = 9
        private val levels = FloatArray(barCount) { 0.18f }
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = initialColor
            style = Paint.Style.FILL
        }
        private val rect = RectF()
        private val corner = ctx.dp(3f)

        fun setBarColor(color: Int) {
            if (paint.color != color) {
                paint.color = color
                invalidate()
            }
        }

        fun pushLevel(level: Float) {
            for (i in 0 until barCount - 1) {
                levels[i] = levels[i + 1]
            }
            levels[barCount - 1] = level.coerceIn(0.14f, 1f)
            invalidate()
        }

        fun reset() {
            for (i in 0 until barCount) levels[i] = 0.18f
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val w = width.toFloat()
            val h = height.toFloat()
            if (w <= 0f || h <= 0f) return
            val slot = w / barCount
            val barW = slot * 0.48f
            for (i in 0 until barCount) {
                val lv = levels[i]
                val barH = (h * (0.22f + 0.78f * lv)).coerceAtMost(h)
                val cx = slot * i + slot / 2f
                val top = (h - barH) / 2f
                rect.set(cx - barW / 2f, top, cx + barW / 2f, top + barH)
                canvas.drawRoundRect(rect, corner, corner, paint)
            }
        }
    }
}
