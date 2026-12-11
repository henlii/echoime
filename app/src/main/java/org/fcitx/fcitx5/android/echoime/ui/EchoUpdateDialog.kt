/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.content.Context
import android.view.View
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import androidx.appcompat.app.AlertDialog
import androidx.lifecycle.LifecycleCoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.fcitx.fcitx5.android.echoime.update.EchoUpdateManager
import splitties.dimensions.dp
import java.io.File
import java.util.Locale

object EchoUpdateDialog {

    private class MaxHeightScrollView(
        context: Context,
        private val maxHeightPx: Int
    ) : ScrollView(context) {
        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            val cappedHeightSpec = if (maxHeightPx > 0) {
                MeasureSpec.makeMeasureSpec(maxHeightPx, MeasureSpec.AT_MOST)
            } else {
                heightMeasureSpec
            }
            super.onMeasure(widthMeasureSpec, cappedHeightSpec)
        }
    }

    private fun fmtSize(bytes: Long): String {
        if (bytes <= 0L) return "未知大小"
        return when {
            bytes < 1024L -> "$bytes B"
            bytes < 1024L * 1024L -> String.format(Locale.US, "%.1f KB", bytes / 1024.0)
            else -> String.format(Locale.US, "%.1f MB", bytes / (1024.0 * 1024.0))
        }
    }

    fun show(
        context: Context,
        lifecycleScope: LifecycleCoroutineScope,
        update: EchoUpdateManager.AvailableUpdate,
        autoStartDownload: Boolean = false
    ) {
        val container = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(context.dp(22), context.dp(14), context.dp(22), context.dp(8))
        }
        val sizeLine = if (update.size > 0L) "安装包大小：${fmtSize(update.size)}\n\n" else ""
        val notesView = TextView(context).apply {
            text = sizeLine + update.notes.ifBlank { "包含体验优化与问题修复，可按需安装。" }
            textSize = 14f
        }
        val statusView = TextView(context).apply {
            textSize = 12.5f
            visibility = View.GONE
            setPadding(0, context.dp(10), 0, context.dp(4))
        }
        val progressBar = ProgressBar(
            context,
            null,
            android.R.attr.progressBarStyleHorizontal
        ).apply {
            max = 100
            visibility = View.GONE
        }
        val maxNotesHeight = minOf(
            context.dp(260),
            (context.resources.displayMetrics.heightPixels * 0.40f).toInt().coerceAtLeast(context.dp(120))
        )
        val notesScrollView = MaxHeightScrollView(context, maxNotesHeight).apply {
            isVerticalScrollBarEnabled = true
            isScrollbarFadingEnabled = false
            addView(
                notesView,
                ViewGroup.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                )
            )
        }
        val matchWrap = LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.WRAP_CONTENT
        )
        container.addView(notesScrollView, matchWrap)
        container.addView(
            statusView,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            )
        )
        container.addView(
            progressBar,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            )
        )

        val dialog = AlertDialog.Builder(context)
            .setTitle("EchoIME v${update.versionName} 版本详情")
            .setView(container)
            .setPositiveButton("下载并安装", null)
            .setNeutralButton("隐藏此版提醒") { _, _ ->
                EchoUpdateManager.skipVersion(update.versionCode)
                Toast.makeText(context, "已隐藏 v${update.versionName} 提醒", Toast.LENGTH_SHORT).show()
            }
            .setNegativeButton("返回", null)
            .create()

        var downloading = false
        var downloadJob: Job? = null
        var verifiedApk: File? = null

        val tryInstallVerified: () -> Unit = {
            val apk = verifiedApk
            if (apk != null && apk.isFile) {
                if (EchoUpdateManager.launchApkInstaller(context, apk)) {
                    dialog.dismiss()
                } else {
                    statusView.visibility = View.VISIBLE
                    statusView.text = "请在系统设置中允许「安装未知应用」，返回后点击下方按钮立即安装"
                    progressBar.visibility = View.VISIBLE
                    progressBar.isIndeterminate = false
                    progressBar.progress = 100
                    dialog.getButton(AlertDialog.BUTTON_POSITIVE)?.apply {
                        visibility = View.VISIBLE
                        isEnabled = true
                        text = "已授权，开始安装"
                    }
                    dialog.getButton(AlertDialog.BUTTON_NEUTRAL)?.visibility = View.GONE
                    dialog.getButton(AlertDialog.BUTTON_NEGATIVE)?.text = "返回"
                }
            }
        }

        val startDownload = {
            if (verifiedApk?.isFile == true) {
                tryInstallVerified()
            } else if (!downloading) {
                downloading = true
                dialog.getButton(AlertDialog.BUTTON_POSITIVE)?.visibility = View.GONE
                dialog.getButton(AlertDialog.BUTTON_NEUTRAL)?.visibility = View.GONE
                dialog.getButton(AlertDialog.BUTTON_NEGATIVE)?.text = "停止下载"
                statusView.visibility = View.VISIBLE
                statusView.text = "正在连接下载…"
                progressBar.visibility = View.VISIBLE
                progressBar.isIndeterminate = true

                downloadJob = lifecycleScope.launch {
                    val res = EchoUpdateManager.downloadAndVerifyApk(
                        context = context,
                        update = update
                    ) { downloaded, total, stage ->
                        progressBar.post {
                            if (total > 0L) {
                                val pct = ((downloaded * 100L) / total).toInt().coerceIn(0, 100)
                                statusView.text = "$stage ${fmtSize(downloaded)} / ${fmtSize(total)} ($pct%)"
                                progressBar.isIndeterminate = false
                                progressBar.progress = pct
                            } else {
                                statusView.text = stage
                            }
                        }
                    }
                    if (!dialog.isShowing) return@launch
                    downloading = false
                    res.onSuccess { apk ->
                        verifiedApk = apk
                        tryInstallVerified()
                    }.onFailure { err ->
                        dialog.getButton(AlertDialog.BUTTON_POSITIVE)?.apply {
                            visibility = View.VISIBLE
                            isEnabled = true
                        }
                        dialog.getButton(AlertDialog.BUTTON_NEUTRAL)?.apply {
                            visibility = View.VISIBLE
                            isEnabled = true
                        }
                        dialog.getButton(AlertDialog.BUTTON_NEGATIVE)?.text = "返回"
                        statusView.text = "下载失败：${err.message ?: "未知错误"}"
                        progressBar.visibility = View.GONE
                    }
                }
            }
        }

        dialog.setOnDismissListener {
            downloadJob?.cancel()
            downloadJob = null
        }

        dialog.setOnShowListener {
            dialog.getButton(AlertDialog.BUTTON_POSITIVE)?.setOnClickListener {
                startDownload()
            }
            if (autoStartDownload) {
                startDownload()
            }
        }
        dialog.show()
    }
}
