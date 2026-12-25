/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.fcitx.fcitx5.android.data.clipboard.db.ClipboardEntry
import org.fcitx.fcitx5.android.echoime.rime.RimeBootstrap
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong

class EchoSyncProtocolTest {

    private val testHttpClient = OkHttpClient.Builder()
        .connectTimeout(2, TimeUnit.SECONDS)
        .readTimeout(2, TimeUnit.SECONDS)
        .writeTimeout(2, TimeUnit.SECONDS)
        .build()

    @Test
    fun syncClipboardHashMatchesProtocolSpec() {
        assertEquals(
            "2CF24DBA5FB0A30E26E83B2AC5B9E29E1B161E5C1FA7425E73043362938B9824",
            SyncClipboardHash.hashText("hello")
        )
        val fileBytes = "demo-image".toByteArray(Charsets.UTF_8)
        val expected = SyncClipboardHash.sha256HexUpper(
            "a.png|${SyncClipboardHash.sha256HexUpper(fileBytes)}".toByteArray(Charsets.UTF_8)
        )
        assertEquals(expected, SyncClipboardHash.hashFile("a.png", fileBytes))
    }

    @Test
    fun syncClipboardUrlNormalizationAndSafety() {
        assertEquals(
            "http://192.168.1.10:5033/SyncClipboard.json",
            SyncClipboardClient.buildJsonUrl("http://192.168.1.10:5033").toString()
        )
        assertEquals(
            "http://192.168.1.10:5033/SyncClipboard.json",
            SyncClipboardClient.buildJsonUrl("http://192.168.1.10:5033/").toString()
        )
        assertEquals(
            "http://192.168.1.10:5033/SyncClipboard.json",
            SyncClipboardClient.buildJsonUrl("http://192.168.1.10:5033/SyncClipboard.json").toString()
        )
        assertTrue(runCatching { SyncClipboardClient.sanitizeDataName("../secret.txt") }.isFailure)
        assertTrue(runCatching { SyncClipboardClient.sanitizeDataName(".") }.isFailure)
    }

    @Test
    fun installationIdValidationBlocksTraversalAndLeadingDot() {
        assertTrue(RimeBootstrap.isValidInstallationId("echoime-android-1a2b3c4d"))
        assertTrue(RimeBootstrap.isValidInstallationId("Device_01.main"))
        assertFalse(RimeBootstrap.isValidInstallationId("."))
        assertFalse(RimeBootstrap.isValidInstallationId(".."))
        assertFalse(RimeBootstrap.isValidInstallationId(".hidden"))
        assertFalse(RimeBootstrap.isValidInstallationId("-leading-dash"))
        assertFalse(RimeBootstrap.isValidInstallationId("a/b"))
        assertFalse(RimeBootstrap.isValidInstallationId("a\\b"))
        assertFalse(RimeBootstrap.isValidInstallationId(""))
        assertFalse(RimeBootstrap.isValidInstallationId("echoime-transfer"))
        assertFalse(RimeBootstrap.isValidInstallationId("EchoIME-Transfer"))
    }

    @Test
    fun installationYamlPreservesOtherFieldsAndHandlesEmptyValue() {
        val tempDir = Files.createTempDirectory("echoime-inst-test").toFile()
        try {
            val rimeDir = File(tempDir, "data/rime").apply { mkdirs() }
            val instFile = File(rimeDir, "installation.yaml")
            instFile.writeText(
                """
                distribution_name: Rime
                sync_dir: "/custom/sync"
                installation_id: ""
                """.trimIndent() + "\n"
            )
            assertEquals(null, RimeBootstrap.readInstallationId(tempDir))
            val updated = RimeBootstrap.updateInstallationId("echoime-test-01", tempDir).getOrThrow()
            assertEquals("echoime-test-01", updated)
            assertEquals("echoime-test-01", RimeBootstrap.readInstallationId(tempDir))
            val text = instFile.readText()
            assertTrue(text.contains("sync_dir: \"/custom/sync\""))
            assertEquals(1, Regex("installation_id:").findAll(text).count())
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun sensitiveAndLoopGuardRulesAllowPrivateSyncAndBlockLoops() {
        // 自建私有服务器场景下，密码、恢复码、安全码、验证码等敏感剪贴板均允许正常同步
        for (sample in listOf(
            "MyP@ssw0rd!",
            "您的密码重置码 123456",
            "1234-5678",
            "12345678",
            "信用卡安全码 4829",
            "Your security code is 482910",
            "482910",
            "123 456",
            "【某平台】您的验证码是 482910，5分钟内有效"
        )) {
            assertTrue(
                "Private SyncClipboard should sync sensitive content: $sample",
                SyncClipboardCoordinator.shouldPushEntry(
                    entry = ClipboardEntry(text = sample, sensitive = true),
                    lastPulledHash = null,
                    lastPulledAtMs = 0L,
                    lastPushedHash = null,
                    lastPushedAtMs = 0L,
                    nowMs = 10_000L
                )
            )
        }

        val normalEntry = ClipboardEntry(text = "普通文本", sensitive = false)
        val hash = SyncClipboardHash.hashText(normalEntry.text)
        // 拉取后 3,000 ms 内防回环拦截
        assertFalse(
            SyncClipboardCoordinator.shouldPushEntry(
                entry = normalEntry,
                lastPulledHash = hash,
                lastPulledAtMs = 10_000L,
                lastPushedHash = null,
                lastPushedAtMs = 0L,
                nowMs = 12_500L
            )
        )
        // 超过 3,000 ms 允许再次推送
        assertTrue(
            SyncClipboardCoordinator.shouldPushEntry(
                entry = normalEntry,
                lastPulledHash = hash,
                lastPulledAtMs = 10_000L,
                lastPushedHash = null,
                lastPushedAtMs = 0L,
                nowMs = 13_500L
            )
        )
        // 自动轮询不得用旧文本覆盖用户刚复制的密码
        assertTrue(
            SyncClipboardCoordinator.shouldSkipAutoApplyPulledText(
                textHash = hash,
                forceManualPull = false,
                lastPulledHash = hash,
                lastPushedHash = null,
                currentLocalText = "MyP@ssw0rd!",
                pulledText = normalEntry.text
            )
        )
        // 手动点“立即拉取”仍允许写回
        assertFalse(
            SyncClipboardCoordinator.shouldSkipAutoApplyPulledText(
                textHash = hash,
                forceManualPull = true,
                lastPulledHash = hash,
                lastPushedHash = null,
                currentLocalText = "MyP@ssw0rd!",
                pulledText = normalEntry.text
            )
        )
        // 推送进行中收到 SSE 回推：必须跳过，避免覆盖系统剪贴板导致重新弹出
        assertTrue(
            SyncClipboardCoordinator.shouldSkipAutoApplyPulledText(
                textHash = hash,
                forceManualPull = false,
                lastPulledHash = null,
                lastPushedHash = null,
                currentLocalText = null,
                pulledText = normalEntry.text,
                inFlightPushHash = hash
            )
        )
        // 进程重启后命中持久化已同步哈希：必须跳过
        assertTrue(
            SyncClipboardCoordinator.shouldSkipAutoApplyPulledText(
                textHash = hash,
                forceManualPull = false,
                lastPulledHash = null,
                lastPushedHash = null,
                currentLocalText = "MyP@ssw0rd!",
                pulledText = normalEntry.text,
                persistedSyncedHash = hash
            )
        )
        // 自动轮询时本地剪贴板已是同一文本：无论内存哈希是否已记录，均跳过写回
        assertTrue(
            SyncClipboardCoordinator.shouldSkipAutoApplyPulledText(
                textHash = hash,
                forceManualPull = false,
                lastPulledHash = null,
                lastPushedHash = null,
                currentLocalText = normalEntry.text,
                pulledText = normalEntry.text
            )
        )
        // 命中已关闭文本哈希（大小写不敏感）：重启后即使本地剪贴板为空，自动同步也必须跳过
        assertTrue(
            SyncClipboardCoordinator.shouldSkipAutoApplyPulledText(
                textHash = hash,
                forceManualPull = false,
                lastPulledHash = null,
                lastPushedHash = null,
                currentLocalText = null,
                pulledText = normalEntry.text,
                persistedDismissedHash = hash.lowercase()
            )
        )
        // 手动拉取仍允许在本地内容不同时写回
        assertFalse(
            SyncClipboardCoordinator.shouldSkipAutoApplyPulledText(
                textHash = hash,
                forceManualPull = true,
                lastPulledHash = null,
                lastPushedHash = null,
                currentLocalText = null,
                pulledText = normalEntry.text,
                persistedDismissedHash = hash
            )
        )

        // 远端附件：命中持久化已同步或已关闭哈希时，自动拉取必须跳过，手动拉取放行
        val attHash = "ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789"
        assertTrue(
            SyncClipboardCoordinator.shouldSkipAutoApplyPulledAttachment(
                attachmentHash = attHash,
                forceManualPull = false,
                lastPulledAttachmentHash = null,
                lastPushedHash = null,
                persistedSyncedAttachmentHash = attHash.lowercase()
            )
        )
        assertTrue(
            SyncClipboardCoordinator.shouldSkipAutoApplyPulledAttachment(
                attachmentHash = attHash,
                forceManualPull = false,
                lastPulledAttachmentHash = null,
                lastPushedHash = null,
                persistedDismissedAttachmentHash = attHash
            )
        )
        assertFalse(
            SyncClipboardCoordinator.shouldSkipAutoApplyPulledAttachment(
                attachmentHash = attHash,
                forceManualPull = true,
                lastPulledAttachmentHash = attHash,
                lastPushedHash = null,
                persistedDismissedAttachmentHash = attHash
            )
        )

        // 附件元数据序列化与解析（兼容文件名包含竖线）
        val meta = SyncClipboardCoordinator.formatAttachmentMeta(attHash.lowercase(), "a|b.png", 2048L)
        val parsed = SyncClipboardCoordinator.parseAttachmentMeta(meta)
        assertEquals(Triple(attHash, "a|b.png", 2048L), parsed)
        assertEquals(null, SyncClipboardCoordinator.parseAttachmentMeta(""))
        assertEquals(null, SyncClipboardCoordinator.parseAttachmentMeta("bad-meta"))
    }

    @Test
    fun endpointFailoverSwitchesToBackupAndDoesNotFailoverOnAuthError() {
        val primary = MockWebServer()
        val backup = MockWebServer()
        primary.start()
        backup.start()
        try {
            val now = AtomicLong(1_000L)
            val config = EndpointConfig(
                primaryUrl = primary.url("/").toString(),
                backupUrl = backup.url("/").toString(),
                username = "u",
                password = "p"
            )
            val failover = EndpointFailover(config, stickyDurationMs = 60_000L) { now.get() }
            val client = SyncClipboardClient(config, testHttpClient, failover)

            // 401 鉴权失败不得误切备用，也不应刷新粘滞状态
            primary.enqueue(MockResponse().setResponseCode(401))
            val authFail = client.pull()
            assertTrue(authFail.isFailure)
            assertEquals(1, primary.requestCount)
            assertEquals(0, backup.requestCount)
            assertFalse(failover.isPreferringBackup())

            // 主 503，自动切换备用 200（带 BOM 和旧大小写字段）
            primary.enqueue(MockResponse().setResponseCode(503))
            backup.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .addHeader("ETag", "\"etag-1\"")
                    .setBody("\uFEFF{\"Type\":\"Text\",\"Clipboard\":\"你好EchoIME\"}")
            )

            val first = client.pull().getOrThrow() as SyncClipboardClient.PullResult.Updated
            assertEquals("你好EchoIME", first.resolvedText)
            assertTrue(first.usedBackup)
            assertTrue(failover.isPreferringBackup())

            // 粘滞窗口内（+10s）：直接命中备用，不再试主，304 跳过
            now.addAndGet(10_000L)
            backup.enqueue(MockResponse().setResponseCode(304).addHeader("ETag", "\"etag-1\""))
            val second = client.pull(lastEtag = "\"etag-1\"").getOrThrow() as SyncClipboardClient.PullResult.NotModified
            assertTrue(second.usedBackup)
            assertEquals(2, primary.requestCount)

            // 窗口到期后（+65s）：重新探测主地址并切回主地址
            now.addAndGet(65_000L)
            primary.enqueue(MockResponse().setResponseCode(200).setBody("{\"type\":\"Text\",\"text\":\"主链恢复\"}"))
            val third = client.pull().getOrThrow() as SyncClipboardClient.PullResult.Updated
            assertEquals("主链恢复", third.resolvedText)
            assertFalse(third.usedBackup)
            assertFalse(failover.isPreferringBackup())
        } finally {
            primary.shutdown()
            backup.shutdown()
        }
    }

    @Test
    fun syncClipboardStreamingDownloadEnforcesSizeLimitForChunkedBody() {
        val server = MockWebServer()
        server.start()
        try {
            val config = EndpointConfig(primaryUrl = server.url("/").toString())
            val client = SyncClipboardClient(config, testHttpClient, maxAttachmentBytes = 16L)

            val oversized = ByteArray(64) { 0x41 }
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody("""{"Type":"Image","File":"big.png"}""")
            )
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setChunkedBody(okio.Buffer().write(oversized), 8)
            )
            val result = client.pull(downloadAttachment = true)
            assertTrue(result.isFailure)
            assertTrue(result.exceptionOrNull() is NonRetryableSyncException)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun syncClipboardPushAndAttachmentDownloadVerifyHash() {
        val server = MockWebServer()
        server.start()
        try {
            val config = EndpointConfig(
                primaryUrl = server.url("/").toString(),
                username = "alice",
                password = "secret"
            )
            val client = SyncClipboardClient(config, testHttpClient)

            server.enqueue(MockResponse().setResponseCode(200))
            val pushRes = client.pushText("测试文本").getOrThrow()
            assertEquals(SyncClipboardHash.hashText("测试文本"), pushRes.hash)

            val putReq = server.takeRequest()
            assertEquals("PUT", putReq.method)
            assertEquals("/SyncClipboard.json", putReq.path)
            assertTrue(putReq.getHeader("Authorization")?.startsWith("Basic ") == true)

            val fileData = byteArrayOf(1, 2, 3, 4, 5)
            val fileHash = SyncClipboardHash.hashFile("photo.png", fileData)
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody(
                        """{"type":"Image","text":"photo.png","hash":"$fileHash","hasData":true,"dataName":"photo.png","size":5}"""
                    )
            )
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody(okio.Buffer().write(fileData))
            )

            val pulled = client.pull(downloadAttachment = true).getOrThrow() as SyncClipboardClient.PullResult.Updated
            assertArrayEquals(fileData, pulled.attachmentBytes)
            assertEquals(fileHash, pulled.effectiveHash)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun webDavPropfindParsesDirectChildrenAndSkipsSelfAndNested() {
        val xml = """
            <?xml version="1.0" encoding="utf-8"?>
            <D:multistatus xmlns:D="DAV:">
              <D:response>
                <D:href>/rime/</D:href>
                <D:propstat>
                  <D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop>
                  <D:status>HTTP/1.1 200 OK</D:status>
                </D:propstat>
              </D:response>
              <D:response>
                <D:href>/rime/echoime-android-1a2b/</D:href>
                <D:propstat>
                  <D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop>
                  <D:status>HTTP/1.1 200 OK</D:status>
                </D:propstat>
              </D:response>
              <D:response>
                <D:href>/rime/rime_ice.userdb.txt</D:href>
                <D:propstat>
                  <D:prop>
                    <D:resourcetype/>
                    <D:getcontentlength>128</D:getcontentlength>
                    <D:getetag>"abc-1"</D:getetag>
                    <D:getlastmodified>Mon, 07 Dec 2026 08:00:00 GMT</D:getlastmodified>
                  </D:prop>
                  <D:status>HTTP/1.1 200 OK</D:status>
                </D:propstat>
                <D:propstat>
                  <D:prop><D:getetag/></D:prop>
                  <D:status>HTTP/1.1 404 Not Found</D:status>
                </D:propstat>
              </D:response>
              <D:response>
                <D:href>/rime/nested/deep.txt</D:href>
                <D:propstat>
                  <D:prop><D:resourcetype/></D:prop>
                  <D:status>HTTP/1.1 200 OK</D:status>
                </D:propstat>
              </D:response>
            </D:multistatus>
        """.trimIndent()

        val entries = WebDavClient.parsePropfindXml(xml, "/rime/")
        assertEquals(2, entries.size)
        assertEquals("echoime-android-1a2b", entries[0].name)
        assertTrue(entries[0].isDirectory)
        assertEquals("rime_ice.userdb.txt", entries[1].name)
        assertFalse(entries[1].isDirectory)
        assertEquals(128L, entries[1].contentLength)
        assertEquals("\"abc-1\"", entries[1].etag)
    }

    @Test
    fun webDavTestConnectionRejects404AndHandlesMkcolPutGet() {
        val server = MockWebServer()
        server.start()
        val tempDir = Files.createTempDirectory("echoime-webdav-test").toFile()
        try {
            val config = EndpointConfig(primaryUrl = server.url("/").toString())
            val client = WebDavClient(config, testHttpClient)

            server.enqueue(MockResponse().setResponseCode(404))
            assertTrue(client.testConnection().isFailure)
            server.takeRequest()

            server.enqueue(MockResponse().setResponseCode(207))
            assertTrue(client.testConnection().isSuccess)
            server.takeRequest()

            server.enqueue(MockResponse().setResponseCode(405))
            assertTrue(client.mkcol("dev-a").isSuccess)
            assertEquals("MKCOL", server.takeRequest().method)

            val src = File(tempDir, "rime_ice.userdb.txt").apply { writeText("自造词\tzi zao ci\tc=3\n") }
            server.enqueue(MockResponse().setResponseCode(201))
            assertTrue(client.putFile("dev-a/rime_ice.userdb.txt", src).isSuccess)
            val putReq = server.takeRequest()
            assertEquals("PUT", putReq.method)
            assertEquals("/dev-a/rime_ice.userdb.txt", putReq.path)

            server.enqueue(MockResponse().setResponseCode(200).setBody("他机词\tta ji ci\tc=5\n"))
            val dst = File(tempDir, "downloaded/rime_ice.userdb.txt")
            assertTrue(client.getFile("dev-b/rime_ice.userdb.txt", dst).isSuccess)
            assertEquals("他机词\tta ji ci\tc=5\n", dst.readText())
            assertFalse(File(dst.parentFile, "${dst.name}.tmp").exists())
        } finally {
            tempDir.deleteRecursively()
            server.shutdown()
        }
    }

    @Test
    fun fileTransferSendModeFollows10MbAutoAndNodePickerRules() {
        val tenMb = EchoFileTransferEngine.SYNC_CLIPBOARD_MAX_BYTES

        assertEquals(
            SendPreparation.AutoSyncClipboard,
            EchoFileTransferEngine.chooseSendPreparation(
                fileCount = 1,
                singleKnownSize = tenMb,
                syncClipboardConfigured = true
            )
        )
        assertTrue(
            EchoFileTransferEngine.chooseSendPreparation(
                fileCount = 1,
                singleKnownSize = tenMb + 1L,
                syncClipboardConfigured = true
            ) is SendPreparation.RequireNodePicker
        )
        assertTrue(
            EchoFileTransferEngine.chooseSendPreparation(
                fileCount = 2,
                singleKnownSize = 1024L,
                syncClipboardConfigured = true
            ) is SendPreparation.RequireNodePicker
        )
        assertTrue(
            EchoFileTransferEngine.chooseSendPreparation(
                fileCount = 1,
                singleKnownSize = -1L,
                syncClipboardConfigured = true
            ) is SendPreparation.RequireNodePicker
        )
        assertTrue(
            EchoFileTransferEngine.chooseSendPreparation(
                fileCount = 1,
                singleKnownSize = 1024L,
                syncClipboardConfigured = false
            ) is SendPreparation.RequireNodePicker
        )
    }

    @Test
    fun syncClipboardAutoPullSkipsOversizeSilentlyAndManualPullDownloads() {
        val server = MockWebServer()
        server.start()
        val tempDir = Files.createTempDirectory("echoime-oversize-test").toFile()
        try {
            val config = EndpointConfig(primaryUrl = server.url("/").toString())
            val client = SyncClipboardClient(config, testHttpClient)
            val twelveMb = 12L * 1024 * 1024

            // 1. 元数据声明 12 MB > 10 MB：自动拉取静默跳过，绝不发起二进制下载请求
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody(
                        """{"type":"File","text":"video.mp4","hash":"AAA111","hasData":true,"dataName":"video.mp4","size":$twelveMb}"""
                    )
            )
            val autoRes = client.pull(
                downloadAttachment = true,
                attachmentOutputDir = tempDir,
                maxDownloadBytes = SyncClipboardClient.AUTO_SYNC_MAX_ATTACHMENT_BYTES,
                skipOversizeAttachment = true
            ).getOrThrow() as SyncClipboardClient.PullResult.Updated
            assertTrue(autoRes.attachmentSkippedOversize)
            assertEquals(twelveMb, autoRes.skippedOversizeBytes)
            assertEquals(null, autoRes.attachmentFile)
            assertEquals(1, server.requestCount)

            // 2. 元数据省略 size 但响应 Content-Length 超限：同样静默跳过不落盘
            val bodyBytes = ByteArray(128) { 0x5A }
            val fileHash = SyncClipboardHash.hashFile("big.bin", bodyBytes)
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody("""{"type":"File","text":"big.bin","hash":"$fileHash","hasData":true,"dataName":"big.bin","size":0}""")
            )
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody(okio.Buffer().write(bodyBytes))
            )
            val headerOversize = client.pull(
                downloadAttachment = true,
                attachmentOutputDir = tempDir,
                maxDownloadBytes = 64L,
                skipOversizeAttachment = true
            ).getOrThrow() as SyncClipboardClient.PullResult.Updated
            assertTrue(headerOversize.attachmentSkippedOversize)
            assertEquals(128L, headerOversize.skippedOversizeBytes)
            assertFalse(File(tempDir, "big.bin").exists())

            // 3. 按需手动拉取（放宽上限、关闭静默跳过）：成功落盘并校验哈希
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody("""{"type":"File","text":"big.bin","hash":"$fileHash","hasData":true,"dataName":"big.bin","size":128}""")
            )
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody(okio.Buffer().write(bodyBytes))
            )
            val manualRes = client.pull(
                downloadAttachment = true,
                attachmentOutputDir = tempDir,
                maxDownloadBytes = SyncClipboardClient.MANUAL_MAX_ATTACHMENT_BYTES,
                skipOversizeAttachment = false
            ).getOrThrow() as SyncClipboardClient.PullResult.Updated
            assertFalse(manualRes.attachmentSkippedOversize)
            assertTrue(manualRes.attachmentFile?.isFile == true)
            assertArrayEquals(bodyBytes, manualRes.attachmentFile!!.readBytes())
        } finally {
            tempDir.deleteRecursively()
            server.shutdown()
        }
    }

    @Test
    fun syncNetworkNodeDiscoveryMergesRegisteredAndRimeNodesAndWebDavBytes() {
        val registered = listOf(
            SyncNetworkNode(
                nodeId = "pc-linux-01",
                displayName = "开发主机 Linux",
                platform = "linux",
                app = "EchoIME Companion",
                lastSeenMs = 200_000L
            ),
            SyncNetworkNode(
                nodeId = "phone-self",
                displayName = "本机不应出现",
                platform = "android",
                lastSeenMs = 300_000L
            )
        )
        val rootEntries = listOf(
            WebDavEntry(name = "phone-self", href = "/phone-self/", isDirectory = true),
            WebDavEntry(name = "echoime-transfer", href = "/echoime-transfer/", isDirectory = true),
            WebDavEntry(name = "pc-linux-01", href = "/pc-linux-01/", isDirectory = true),
            WebDavEntry(
                name = "laptop-win11",
                href = "/laptop-win11/",
                isDirectory = true,
                lastModified = "Mon, 07 Dec 2026 08:00:00 GMT"
            )
        )

        val merged = EchoFileTransferEngine.mergeDiscoveredNodes(
            selfId = "phone-self",
            registeredNodes = registered,
            rimeRootEntries = rootEntries
        )
        assertEquals(2, merged.size)
        // laptop-win11 has newer RFC-1123 timestamp (2026) than mock 200_000L
        assertEquals("laptop-win11", merged[0].nodeId)
        assertTrue(merged[0].discoveredFromRime)
        assertEquals("pc-linux-01", merged[1].nodeId)
        assertEquals("开发主机 Linux", merged[1].displayName)
        assertFalse(merged[1].discoveredFromRime)

        // WebDAV putBytes / getBytes 基础验证
        val server = MockWebServer()
        server.start()
        try {
            val client = WebDavClient(EndpointConfig(primaryUrl = server.url("/").toString()), testHttpClient)
            val payload = """{"nodeId":"phone-self"}""".toByteArray(Charsets.UTF_8)
            server.enqueue(MockResponse().setResponseCode(201))
            assertTrue(client.putBytes("echoime-transfer/_nodes/phone-self.json", payload).isSuccess)
            val putReq = server.takeRequest()
            assertEquals("PUT", putReq.method)
            assertEquals("/echoime-transfer/_nodes/phone-self.json", putReq.path)

            server.enqueue(MockResponse().setResponseCode(200).setBody(okio.Buffer().write(payload)))
            val fetched = client.getBytes("echoime-transfer/_nodes/phone-self.json").getOrThrow()
            assertArrayEquals(payload, fetched)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun syncClipboardStreamingFilePushAndDirDownloadVerifyHash() {
        val server = MockWebServer()
        server.start()
        val tempDir = Files.createTempDirectory("echoime-sc-stream-test").toFile()
        try {
            val config = EndpointConfig(primaryUrl = server.url("/").toString())
            val client = SyncClipboardClient(config, testHttpClient)

            val srcBytes = ByteArray(4096) { (it % 251).toByte() }
            val srcFile = File(tempDir, "shot.png").apply { writeBytes(srcBytes) }
            val expectedHash = SyncClipboardHash.hashFile("shot.png", srcBytes)
            assertEquals(expectedHash, SyncClipboardHash.hashFile("shot.png", srcFile))

            server.enqueue(MockResponse().setResponseCode(200))
            server.enqueue(MockResponse().setResponseCode(200))
            val pushRes = client.pushFile("shot.png", srcFile, isImage = true).getOrThrow()
            assertEquals(expectedHash, pushRes.hash)

            val fileReq = server.takeRequest()
            assertEquals("PUT", fileReq.method)
            assertEquals("/file/shot.png", fileReq.path)
            assertArrayEquals(srcBytes, fileReq.body.readByteArray())

            val metaReq = server.takeRequest()
            assertEquals("PUT", metaReq.method)
            assertEquals("/SyncClipboard.json", metaReq.path)
            val metaBody = metaReq.body.readUtf8()
            assertTrue(metaBody.contains("\"type\":\"Image\""))
            assertTrue(metaBody.contains(expectedHash))

            // 流式下载至目录并校验哈希
            val outDir = File(tempDir, "cache")
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody(
                        """{"type":"Image","text":"shot.png","hash":"$expectedHash","hasData":true,"dataName":"shot.png","size":${srcBytes.size}}"""
                    )
            )
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody(okio.Buffer().write(srcBytes))
            )
            val pulled = client.pull(downloadAttachment = true, attachmentOutputDir = outDir)
                .getOrThrow() as SyncClipboardClient.PullResult.Updated
            assertEquals(null, pulled.attachmentBytes)
            val savedFile = pulled.attachmentFile!!
            assertTrue(savedFile.isFile)
            assertArrayEquals(srcBytes, savedFile.readBytes())
            assertFalse(File(outDir, "shot.png.tmp").exists())

            // 哈希不匹配必须拒绝并清理临时文件
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody(
                        """{"type":"Image","text":"bad.png","hash":"0000000000000000","hasData":true,"dataName":"bad.png","size":${srcBytes.size}}"""
                    )
            )
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody(okio.Buffer().write(srcBytes))
            )
            val badPull = client.pull(downloadAttachment = true, attachmentOutputDir = outDir)
            assertTrue(badPull.isFailure)
            assertTrue(badPull.exceptionOrNull() is NonRetryableSyncException)
            assertFalse(File(outDir, "bad.png").exists())
            assertFalse(File(outDir, "bad.png.tmp").exists())
        } finally {
            tempDir.deleteRecursively()
            server.shutdown()
        }
    }

    @Test
    fun webDavDeleteAndRimeSyncSkipsTransferDir() {
        val server = MockWebServer()
        server.start()
        try {
            val config = EndpointConfig(primaryUrl = server.url("/").toString())
            val client = WebDavClient(config, testHttpClient)

            server.enqueue(MockResponse().setResponseCode(204))
            assertTrue(client.delete("${EchoFileTransferEngine.WEBDAV_TRANSFER_DIR}/demo.zip").isSuccess)
            val delReq = server.takeRequest()
            assertEquals("DELETE", delReq.method)
            assertEquals("/echoime-transfer/demo.zip", delReq.path)

            server.enqueue(MockResponse().setResponseCode(404))
            assertTrue(client.delete("${EchoFileTransferEngine.WEBDAV_TRANSFER_DIR}/gone.zip").isSuccess)
            server.takeRequest()

            server.enqueue(MockResponse().setResponseCode(401))
            val unauth = client.delete("${EchoFileTransferEngine.WEBDAV_TRANSFER_DIR}/locked.zip")
            assertTrue(unauth.isFailure)
            assertTrue(unauth.exceptionOrNull() is NonRetryableSyncException)
        } finally {
            server.shutdown()
        }

        // Rime WebDAV 词库同步必须跳过 echoime-transfer 中转目录
        val transferDirEntry = WebDavEntry(
            name = EchoFileTransferEngine.WEBDAV_TRANSFER_DIR,
            href = "/echoime-transfer/",
            isDirectory = true
        )
        val otherDeviceEntry = WebDavEntry(
            name = "pc-linux-01",
            href = "/pc-linux-01/",
            isDirectory = true
        )
        assertFalse(RimeWebDavSyncEngine.isSyncableOtherDeviceDir(transferDirEntry, "phone-01"))
        assertTrue(RimeWebDavSyncEngine.isSyncableOtherDeviceDir(otherDeviceEntry, "phone-01"))
    }

    @Test
    fun fileTransferNameSanitizationAndDeduplication() {
        val safe = EchoFileTransferEngine.sanitizeTransferFileName("../dir/a:b?.png", "image/png")
        assertFalse(safe.contains('/'))
        assertFalse(safe.contains(':'))
        assertFalse(safe.contains('?'))
        assertTrue(safe.endsWith(".png"))

        val fallback = EchoFileTransferEngine.sanitizeTransferFileName(null, "image/jpeg")
        assertTrue(fallback.startsWith("echoime_"))
        assertTrue(fallback.endsWith(".jpg"))

        val used = mutableSetOf<String>()
        assertEquals("photo.png", EchoFileTransferEngine.deduplicateFileName("photo.png", used))
        assertEquals("photo_2.png", EchoFileTransferEngine.deduplicateFileName("photo.png", used))
        assertEquals("photo_3.png", EchoFileTransferEngine.deduplicateFileName("photo.png", used))

        // 超长中文文件名按 UTF-8 字节截断，确保不触发 ENAMETOOLONG 且保留扩展名
        val longChinese = "测试长文件名".repeat(40) + ".png"
        val truncated = EchoFileTransferEngine.sanitizeTransferFileName(longChinese, "image/png")
        assertTrue(truncated.toByteArray(Charsets.UTF_8).size <= 180)
        assertTrue(truncated.endsWith(".png"))
    }

    @Test
    fun syncClipboardPullSkipsDownloadWhenHashAlreadyKnownAndDetectsImageMagic() {
        val server = MockWebServer()
        server.start()
        val tempDir = Files.createTempDirectory("echoime-skip-magic-test").toFile()
        try {
            val config = EndpointConfig(primaryUrl = server.url("/").toString())
            val client = SyncClipboardClient(config, testHttpClient)

            val knownHash = "ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789"
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody(
                        """{"type":"Image","text":"same.png","hash":"$knownHash","hasData":true,"dataName":"same.png","size":1048576}"""
                    )
            )
            // 命中已知 hash 时绝不发起第 2 次文件下载请求
            val pulled = client.pull(
                downloadAttachment = true,
                attachmentOutputDir = tempDir,
                skipAttachmentHashes = setOf(knownHash)
            ).getOrThrow() as SyncClipboardClient.PullResult.Updated
            assertTrue(pulled.attachmentSkippedByHash)
            assertEquals(1, server.requestCount)
            assertEquals(null, pulled.attachmentFile)

            // 魔数 MIME 识别：无后缀 PNG/JPEG 均可识别，未知二进制不伪造 image/*
            val pngNoExt = File(tempDir, "clipboard_img").apply {
                writeBytes(byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A))
            }
            val (pngMime, pngIsImg) = EchoFileTransferEngine.resolveEffectiveMimeAndIsImage(
                pngNoExt, "clipboard_img", declaredImage = true
            )
            assertEquals("image/png", pngMime)
            assertTrue(pngIsImg)

            val unknownNoExt = File(tempDir, "raw_blob").apply {
                writeBytes(byteArrayOf(0x01, 0x02, 0x03, 0x04, 0x05))
            }
            val (rawMime, rawIsImg) = EchoFileTransferEngine.resolveEffectiveMimeAndIsImage(
                unknownNoExt, "raw_blob", declaredImage = true
            )
            assertEquals("application/octet-stream", rawMime)
            assertFalse(rawIsImg)

            // Rime 同步目录排除忽略大小写
            val mixedCaseTransfer = WebDavEntry(
                name = "EchoIME-Transfer",
                href = "/EchoIME-Transfer/",
                isDirectory = true
            )
            assertFalse(RimeWebDavSyncEngine.isSyncableOtherDeviceDir(mixedCaseTransfer, "phone-01"))

            // 防范 0@authority 绕过自属 ContentProvider 校验
            assertTrue(
                EchoFileTransferEngine.isSelfPackageAuthority(
                    "0@io.github.henlii.echoime.echoime.fileprovider",
                    "io.github.henlii.echoime"
                )
            )
            assertFalse(
                EchoFileTransferEngine.isSelfPackageAuthority(
                    "0@com.android.providers.media.documents",
                    "io.github.henlii.echoime"
                )
            )

            // 传输目录白名单：放行 shared 与含合法 nodeId 的 inbox，拦截 _nodes 与目录穿越
            EchoFileTransferEngine.validateTransferRelativeDir(EchoFileTransferEngine.SHARED_SUBDIR)
            EchoFileTransferEngine.validateTransferRelativeDir("${EchoFileTransferEngine.INBOX_ROOT_SUBDIR}/pc..home")
            assertTrue(runCatching {
                EchoFileTransferEngine.validateTransferRelativeDir(EchoFileTransferEngine.NODES_SUBDIR)
            }.isFailure)
            assertTrue(runCatching {
                EchoFileTransferEngine.validateTransferRelativeDir("${EchoFileTransferEngine.INBOX_ROOT_SUBDIR}/../_nodes")
            }.isFailure)

            // 超限文本载荷改为截断保留前段、丢弃尾部，不再整条跳过
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody("""{"type":"Text","text":"1234567890","hash":"","hasData":false,"dataName":"","size":10,"html":"<b>1234567890</b>"}""")
            )
            val oversizeText = client.pull(
                downloadAttachment = true,
                maxDownloadBytes = 4L,
                skipOversizeAttachment = true
            ).getOrThrow() as SyncClipboardClient.PullResult.Updated
            assertFalse(oversizeText.attachmentSkippedOversize)
            assertEquals("1234", oversizeText.resolvedText)
            assertEquals("", oversizeText.resolvedHtml)
        } finally {
            tempDir.deleteRecursively()
            server.shutdown()
        }
    }

    @Test
    fun richTextAndUtf8TruncationPreservePrefixAndFormat() {
        assertEquals("你好", SyncClipboardHash.truncateUtf8Bytes("你好世界", 7))
        assertEquals("A", SyncClipboardHash.truncateUtf8Bytes("A😀B", 4))
        assertEquals("A😀", SyncClipboardHash.truncateUtf8Bytes("A😀B", 5))
        // UTF-16 截断不得劈开 emoji 代理对
        assertEquals("A", SyncClipboardHash.truncateUtf16Chars("A😀B", 2))
        assertEquals("A😀", SyncClipboardHash.truncateUtf16Chars("A😀B", 3))

        val (t1, h1) = SyncClipboardHash.prepareRichText("hello", "<b>hello</b>", 64)
        assertEquals("hello", t1)
        assertEquals("<b>hello</b>", h1)

        val (t2, h2) = SyncClipboardHash.prepareRichText("hello", "<b>hello</b>", 10)
        assertEquals("hello", t2)
        assertEquals("", h2)

        val (t3, h3) = SyncClipboardHash.prepareRichText("你好世界", "<b>你好世界</b>", 7)
        assertEquals("你好", t3)
        assertEquals("", h3)

        assertEquals(SyncClipboardHash.hashText("纯文本"), SyncClipboardHash.hashRichText("纯文本", ""))
        assertTrue(
            SyncClipboardHash.hashText("加粗") != SyncClipboardHash.hashRichText("加粗", "<b>加粗</b>")
        )
        // 相同纯文本但远端带富文本格式时，自动拉取不应被误判为本地已一致
        val richHash = SyncClipboardHash.hashRichText("hello", "<b>hello</b>")
        assertFalse(
            SyncClipboardCoordinator.shouldSkipAutoApplyPulledText(
                textHash = richHash,
                forceManualPull = false,
                lastPulledHash = null,
                lastPushedHash = null,
                currentLocalText = "hello",
                pulledText = "hello",
                pulledHtml = "<b>hello</b>",
                currentLocalHtml = ""
            )
        )
    }

    @Test
    fun syncClipboardRichTextPushKeepsPlainProtocolHashAndCapturesEtag() {
        val server = MockWebServer()
        server.start()
        try {
            val config = EndpointConfig(primaryUrl = server.url("/").toString())
            val client = SyncClipboardClient(config, testHttpClient)

            server.enqueue(MockResponse().setResponseCode(200).addHeader("ETag", "\"etag-rich-1\""))
            val pushRes = client.pushText("加粗", "<b>加粗</b>").getOrThrow()
            // 内部返回富文本哈希与 ETag 供防回环与 SSE 去重
            assertEquals(SyncClipboardHash.hashRichText("加粗", "<b>加粗</b>"), pushRes.hash)
            assertEquals("\"etag-rich-1\"", pushRes.etag)

            val putReq = server.takeRequest()
            val bodyStr = putReq.body.readUtf8()
            val payload = SyncClipboardJson.decodeFromString<SyncClipboardPayload>(bodyStr)
            // 协议层 hash 必须严格等于纯文本 SHA-256，确保官方 SyncClipboard.Desktop 验签通过
            assertEquals(SyncClipboardHash.hashText("加粗"), payload.hash)
            assertEquals("<b>加粗</b>", payload.html)

            // 拉取时即使 JSON 里的 hash 是纯文本哈希，effectiveHash 仍按 (text, html) 计算以区分格式变化
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .addHeader("ETag", "\"etag-rich-1\"")
                    .setBody(bodyStr)
            )
            val pulled = client.pull().getOrThrow() as SyncClipboardClient.PullResult.Updated
            assertEquals("加粗", pulled.resolvedText)
            assertEquals("<b>加粗</b>", pulled.resolvedHtml)
            assertEquals(SyncClipboardHash.hashRichText("加粗", "<b>加粗</b>"), pulled.effectiveHash)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun syncClipboardPullRetryRecoversTransientFailureAndStopsOnAuthError() = kotlinx.coroutines.runBlocking {
        var attempts = 0
        var evicted = 0
        val recovered = SyncClipboardCoordinator.executePullWithRetry(
            retryDelayMs = 1L,
            onBeforeRetry = { evicted++ },
            waitForRetry = {},
            attempt = {
                attempts++
                if (attempts == 1) Result.failure(java.io.IOException("stale socket timeout"))
                else Result.success("ok")
            }
        )
        assertEquals("ok", recovered.getOrNull())
        assertEquals(2, attempts)
        assertEquals(1, evicted)

        var authAttempts = 0
        var authEvicted = 0
        val authFail = SyncClipboardCoordinator.executePullWithRetry(
            retryDelayMs = 1L,
            onBeforeRetry = { authEvicted++ },
            waitForRetry = {},
            attempt = {
                authAttempts++
                Result.failure<String>(NonRetryableSyncException("HTTP 401"))
            }
        )
        assertTrue(authFail.exceptionOrNull() is NonRetryableSyncException)
        assertEquals(1, authAttempts)
        assertEquals(0, authEvicted)
    }

    @Test
    fun syncClipboardPushRetryHandlesTransientNonRetryableAndSuperseded() = kotlinx.coroutines.runBlocking {
        // 1. 瞬时网络异常自动重试并在第 3 次成功
        var attempts = 0
        val okRes = SyncClipboardCoordinator.executePushWithRetry(
            retryDelaysMs = longArrayOf(1L, 1L),
            waitForNext = { false },
            attempt = {
                attempts++
                if (attempts < 3) Result.failure(java.io.IOException("network blip"))
                else Result.success("ok")
            }
        )
        assertEquals("ok", okRes?.getOrNull())
        assertEquals(3, attempts)

        // 2. 认证/不可重试错误立即终止，只试 1 次
        var nonRetryAttempts = 0
        val authRes = SyncClipboardCoordinator.executePushWithRetry(
            retryDelaysMs = longArrayOf(1L, 1L),
            waitForNext = { false },
            attempt = {
                nonRetryAttempts++
                Result.failure<String>(NonRetryableSyncException("401"))
            }
        )
        assertTrue(authRes?.exceptionOrNull() is NonRetryableSyncException)
        assertEquals(1, nonRetryAttempts)

        // 3. 等待重试期间被新复制顶替，立即中止返回 null
        var supersededAttempts = 0
        val supersededRes = SyncClipboardCoordinator.executePushWithRetry(
            retryDelaysMs = longArrayOf(1000L, 2000L),
            waitForNext = { true },
            attempt = {
                supersededAttempts++
                Result.failure<String>(java.io.IOException("offline"))
            }
        )
        assertEquals(null, supersededRes)
        assertEquals(1, supersededAttempts)
    }

    @Test
    fun unifiedEndpointsMigrationAuthAndSseParsing() {
        // 1. 同一地址自动合并到统一配置
        val merged = EchoSyncEndpoints.computeLegacyMigration(
            EchoSyncEndpoints.LegacyMigrationInput(
                serverPrimary = "",
                serverBackup = "",
                serverUser = "",
                serverPass = "",
                useSeparate = false,
                scPrimary = "http://192.168.1.10:5034/",
                scBackup = "http://192.168.1.11:5034",
                scUser = "alice",
                scPass = "pw",
                rimePrimary = "http://192.168.1.10:5034",
                rimeBackup = "",
                rimeUser = "alice",
                rimePass = "pw"
            )
        )
        assertTrue(merged.changed)
        assertFalse(merged.useSeparate)
        assertEquals("http://192.168.1.10:5034", merged.serverPrimary)
        assertEquals("http://192.168.1.11:5034", merged.serverBackup)

        // 2. 不同地址自动开启独立覆盖模式
        val split = EchoSyncEndpoints.computeLegacyMigration(
            EchoSyncEndpoints.LegacyMigrationInput(
                serverPrimary = "",
                serverBackup = "",
                serverUser = "",
                serverPass = "",
                useSeparate = false,
                scPrimary = "http://192.168.1.10:5033",
                scBackup = "",
                scUser = "u1",
                scPass = "p1",
                rimePrimary = "http://192.168.1.10:5034",
                rimeBackup = "",
                rimeUser = "u2",
                rimePass = "p2"
            )
        )
        assertTrue(split.changed)
        assertTrue(split.useSeparate)

        // 2b. 同地址同用户名但不同密码/令牌，必须开启独立覆盖防止 401
        val splitPass = EchoSyncEndpoints.computeLegacyMigration(
            EchoSyncEndpoints.LegacyMigrationInput(
                serverPrimary = "",
                serverBackup = "",
                serverUser = "",
                serverPass = "",
                useSeparate = false,
                scPrimary = "http://192.168.1.10:5034",
                scBackup = "",
                scUser = "",
                scPass = "token-a",
                rimePrimary = "http://192.168.1.10:5034",
                rimeBackup = "",
                rimeUser = "",
                rimePass = "token-b"
            )
        )
        assertTrue(splitPass.changed)
        assertTrue(splitPass.useSeparate)

        // 3. Basic 与 Bearer 认证头
        val basicCfg = EndpointConfig("http://192.168.1.10:5034", username = "alice", password = "pw")
        assertTrue(basicCfg.authorizationHeader()?.startsWith("Basic ") == true)
        val bearerCfg = EndpointConfig("http://192.168.1.10:5034", username = "", password = "my-token-123")
        assertEquals("Bearer my-token-123", bearerCfg.authorizationHeader())

        // 4. SSE clipboard etag 解析与同文本 HTML 变更不误跳过校验
        val etag = SyncClipboardCoordinator.parseSseClipboardEtag(
            """{"kind":"clipboard","etag":"\"abc123\"","hash":"XYZ","type":"Text","ts":1}"""
        )
        assertEquals("\"abc123\"", etag)
        assertTrue(
            SyncClipboardCoordinator.shouldSkipSseClipboardEvent(
                remoteEtag = "\"e1\"",
                remoteHash = "PLAIN_HASH",
                lastEtag = "\"e1\"",
                lastPushedHash = "PLAIN_HASH",
                lastPulledHash = null,
                inFlightPushHash = null
            )
        )
        assertFalse(
            SyncClipboardCoordinator.shouldSkipSseClipboardEvent(
                remoteEtag = "\"e2\"",
                remoteHash = "PLAIN_HASH",
                lastEtag = "\"e1\"",
                lastPushedHash = null,
                lastPulledHash = "PLAIN_HASH",
                inFlightPushHash = null
            )
        )
    }

    @Test
    fun nativeToastGateSuppressesDuringSyncAndGraceWindow() {
        var nowMs = 10_000L
        org.fcitx.fcitx5.android.core.FcitxNativeToastGate.resetForTest()
        org.fcitx.fcitx5.android.core.FcitxNativeToastGate.clock = { nowMs }
        try {
            assertFalse(org.fcitx.fcitx5.android.core.FcitxNativeToastGate.isSuppressed())
            org.fcitx.fcitx5.android.core.FcitxNativeToastGate.beginSuppress()
            assertTrue(org.fcitx.fcitx5.android.core.FcitxNativeToastGate.isSuppressed())

            org.fcitx.fcitx5.android.core.FcitxNativeToastGate.endSuppress(graceMs = 3_500L)
            nowMs += 3_000L
            assertTrue(org.fcitx.fcitx5.android.core.FcitxNativeToastGate.isSuppressed())

            nowMs += 600L
            assertFalse(org.fcitx.fcitx5.android.core.FcitxNativeToastGate.isSuppressed())
        } finally {
            org.fcitx.fcitx5.android.core.FcitxNativeToastGate.resetForTest()
        }
    }
}
