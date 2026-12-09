/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class EchoUpdateManagerTest {

    @Test
    fun mirrorPrefixAppliesOnlyToGitHubUrls() {
        assertEquals(
            "https://mirror.example.com/https://github.com/henlii/echoime/releases/latest/download/update-manifest.json",
            EchoUpdateManager.applyMirror(
                "https://github.com/henlii/echoime/releases/latest/download/update-manifest.json",
                "https://mirror.example.com/"
            )
        )
        assertEquals(
            "https://selfhost.example.com/update.json",
            EchoUpdateManager.applyMirror(
                "https://selfhost.example.com/update.json",
                "https://mirror.example.com"
            )
        )
    }

    @Test
    fun selectsBestAbiWithUniversalFallback() {
        val arm64 = EchoUpdateManager.ApkArtifact(url = "https://example.com/arm64.apk")
        val uni = EchoUpdateManager.ApkArtifact(url = "https://example.com/uni.apk")
        val map = mapOf("arm64-v8a" to arm64, "universal" to uni)

        assertEquals(arm64, EchoUpdateManager.selectBestApk(map, listOf("arm64-v8a", "armeabi-v7a")))
        assertEquals(uni, EchoUpdateManager.selectBestApk(map, listOf("x86_64")))
        assertNull(EchoUpdateManager.selectBestApk(emptyMap(), listOf("arm64-v8a")))
    }

    @Test
    fun candidateUrlsFallsBackToDirect() {
        assertEquals(
            listOf(
                "https://mirror.example.com/https://github.com/a/b/c.apk",
                "https://github.com/a/b/c.apk"
            ),
            EchoUpdateManager.candidateUrls("https://github.com/a/b/c.apk", "https://mirror.example.com")
        )
        assertEquals(
            listOf("https://github.com/a/b/c.apk"),
            EchoUpdateManager.candidateUrls("https://github.com/a/b/c.apk", "")
        )
    }
}
