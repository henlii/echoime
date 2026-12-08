/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.Manifest
import android.content.pm.PackageManager
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import org.fcitx.fcitx5.android.R

/**
 * 轻量麦克风运行时权限申请页：
 * 当用户在输入法内首次按住空格语音输入且尚未授予 RECORD_AUDIO 权限时拉起，授权完成后立即关闭。
 */
class EchoVoicePermissionActivity : ComponentActivity() {

    private val requestMicLauncher =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            val msgRes = if (granted) {
                R.string.echo_voice_permission_granted_toast
            } else {
                R.string.echo_voice_permission_denied_toast
            }
            Toast.makeText(applicationContext, msgRes, Toast.LENGTH_SHORT).show()
            finish()
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val granted = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.RECORD_AUDIO
        ) == PackageManager.PERMISSION_GRANTED
        if (granted) {
            finish()
            return
        }
        requestMicLauncher.launch(Manifest.permission.RECORD_AUDIO)
    }
}
