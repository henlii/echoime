/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2025 Fcitx5 for Android Contributors
 */

package org.fcitx.fcitx5.android.input.candidates.horizontal

import androidx.lifecycle.lifecycleScope
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.launch
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.core.CandidateWord
import org.fcitx.fcitx5.android.core.FcitxEvent
import org.fcitx.fcitx5.android.daemon.launchOnReady
import org.fcitx.fcitx5.android.input.bar.ExpandButtonStateMachine.BooleanKey.ExpandedCandidatesEmpty
import org.fcitx.fcitx5.android.input.bar.ExpandButtonStateMachine.TransitionEvent.ExpandedCandidatesUpdated
import org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent
import org.fcitx.fcitx5.android.input.broadcast.InputBroadcastReceiver
import org.fcitx.fcitx5.android.input.candidates.CandidateViewHolder
import org.fcitx.fcitx5.android.input.dependency.UniqueViewComponent
import org.fcitx.fcitx5.android.input.dependency.context
import org.fcitx.fcitx5.android.input.dependency.fcitx
import org.fcitx.fcitx5.android.input.dependency.inputMethodService
import org.fcitx.fcitx5.android.input.dependency.inputView
import org.fcitx.fcitx5.android.input.dependency.theme
import org.mechdancer.dependency.manager.must
import kotlin.math.max

class HorizontalCandidateComponent :
    UniqueViewComponent<HorizontalCandidateComponent, RecyclerView>(), InputBroadcastReceiver {

    private val context by manager.context()
    private val service by manager.inputMethodService()
    private val fcitx by manager.fcitx()
    private val theme by manager.theme()
    private val inputView by manager.inputView()
    private val bar: KawaiiBarComponent by manager.must()

    private var generation: Long = 0L
    private var reportedGeneration: Long = -1L
    private var loadMoreJob: Job? = null
    private var isLoadingMore: Boolean = false
    private var hasMoreCandidates: Boolean = false
    private var isLocalPredictionMode: Boolean = false
    private var onLocalPredictionClick: ((String) -> Unit)? = null

    // Since expanded candidate window is created once the expand button was clicked,
    // we need to replay the last offset
    private val _expandedCandidateOffset = MutableSharedFlow<Int>(
        replay = 1,
        onBufferOverflow = BufferOverflow.DROP_OLDEST
    )

    val expandedCandidateOffset = _expandedCandidateOffset.asSharedFlow()

    private fun refreshExpanded(visibleCount: Int) {
        _expandedCandidateOffset.tryEmit(visibleCount)
        val isEmpty = if (adapter.itemCount == 0) {
            true
        } else {
            adapter.total >= 0 && adapter.total <= visibleCount
        }
        bar.expandButtonStateMachine.push(
            ExpandedCandidatesUpdated,
            ExpandedCandidatesEmpty to isEmpty
        )
    }

    val adapter: HorizontalCandidateViewAdapter by lazy {
        object : HorizontalCandidateViewAdapter(theme) {
            override fun onBindViewHolder(holder: CandidateViewHolder, position: Int) {
                super.onBindViewHolder(holder, position)
                holder.itemView.setOnClickListener {
                    if (isLocalPredictionMode) {
                        onLocalPredictionClick?.invoke(holder.candidate.text)
                    } else {
                        org.fcitx.fcitx5.android.echoime.ai.EchoSpatialTouchModel.confirmPendingTap()
                        fcitx.launchOnReady { it.select(holder.idx) }
                    }
                }
                holder.itemView.setOnLongClickListener {
                    if (isLocalPredictionMode) {
                        true
                    } else {
                        inputView.showCandidateActionMenu(holder.idx, holder.candidate.text, holder.ui.root)
                        true
                    }
                }
            }

            override fun onViewRecycled(holder: CandidateViewHolder) {
                holder.itemView.setOnClickListener(null)
                holder.itemView.setOnLongClickListener(null)
                super.onViewRecycled(holder)
            }
        }
    }

    val layoutManager: LinearLayoutManager by lazy {
        object : LinearLayoutManager(context, HORIZONTAL, false) {
            override fun canScrollVertically() = false

            override fun onLayoutCompleted(state: RecyclerView.State) {
                super.onLayoutCompleted(state)
                if (adapter.itemCount > 0 && reportedGeneration != generation) {
                    reportedGeneration = generation
                    val lastComplete = findLastCompletelyVisibleItemPosition()
                    val visibleCount = max(lastComplete + 1, childCount).coerceAtLeast(1)
                    refreshExpanded(visibleCount)
                }
            }
        }
    }

    private fun maybeLoadMore() {
        if (isLoadingMore || !hasMoreCandidates) return
        val lastVisible = layoutManager.findLastVisibleItemPosition()
        if (lastVisible < adapter.itemCount - 6) return
        val gen = generation
        val offset = adapter.itemCount
        isLoadingMore = true
        loadMoreJob = service.lifecycleScope.launch {
            val more = runCatching {
                fcitx.runOnReady { getCandidates(offset, LOAD_MORE_PAGE_SIZE) }
            }.getOrDefault(emptyArray())
            if (gen != generation) return@launch
            isLoadingMore = false
            if (more.isEmpty()) {
                hasMoreCandidates = false
                return@launch
            }
            adapter.appendCandidates(more)
            hasMoreCandidates = more.size >= LOAD_MORE_PAGE_SIZE &&
                (adapter.total < 0 || adapter.itemCount < adapter.total)
        }
    }

    override val view by lazy {
        RecyclerView(context).apply {
            id = R.id.candidate_view
            itemAnimator = null
            overScrollMode = RecyclerView.OVER_SCROLL_IF_CONTENT_SCROLLS
            adapter = this@HorizontalCandidateComponent.adapter
            layoutManager = this@HorizontalCandidateComponent.layoutManager
            addOnScrollListener(object : RecyclerView.OnScrollListener() {
                override fun onScrolled(recyclerView: RecyclerView, dx: Int, dy: Int) {
                    if (dx > 0) {
                        maybeLoadMore()
                    }
                }
            })
        }
    }

    override fun onCandidateUpdate(data: FcitxEvent.CandidateListEvent.Data) {
        generation++
        loadMoreJob?.cancel()
        loadMoreJob = null
        isLoadingMore = false
        isLocalPredictionMode = false
        onLocalPredictionClick = null
        val candidates = data.candidates
        val total = data.total
        hasMoreCandidates = candidates.isNotEmpty() && (total < 0 || candidates.size < total)
        adapter.updateCandidates(candidates, total)
        view.scrollToPosition(0)
        if (candidates.isEmpty()) {
            reportedGeneration = generation
            refreshExpanded(0)
        }
    }

    fun showLocalPredictions(words: List<String>, onClick: (String) -> Unit) {
        generation++
        reportedGeneration = generation
        loadMoreJob?.cancel()
        loadMoreJob = null
        isLoadingMore = false
        hasMoreCandidates = false
        isLocalPredictionMode = true
        onLocalPredictionClick = onClick
        val items = Array(words.size) { i -> CandidateWord("", words[i], "") }
        adapter.updateCandidates(items, items.size)
        view.scrollToPosition(0)
    }

    fun clearLocalPredictions() {
        if (!isLocalPredictionMode) return
        generation++
        reportedGeneration = generation
        isLocalPredictionMode = false
        onLocalPredictionClick = null
        adapter.updateCandidates(emptyArray(), 0)
    }

    companion object {
        private const val LOAD_MORE_PAGE_SIZE = 32
    }
}
