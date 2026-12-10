/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2026 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.input.status

import android.annotation.SuppressLint
import android.content.Intent
import android.content.res.ColorStateList
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.TextView
import androidx.lifecycle.lifecycleScope
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.ItemTouchHelper
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.core.Action
import org.fcitx.fcitx5.android.daemon.FcitxConnection
import org.fcitx.fcitx5.android.daemon.launchOnReady
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.theme.ThemeManager
import org.fcitx.fcitx5.android.echoime.ui.EchoToolbarCatalog
import org.fcitx.fcitx5.android.echoime.update.EchoUpdateManager
import org.fcitx.fcitx5.android.echoime.voice.EchoVoiceController
import org.fcitx.fcitx5.android.ui.main.MainActivity
import org.fcitx.fcitx5.android.input.FcitxInputMethodService
import org.fcitx.fcitx5.android.input.broadcast.InputBroadcastReceiver
import org.fcitx.fcitx5.android.input.dependency.fcitx
import org.fcitx.fcitx5.android.input.dependency.inputMethodService
import org.fcitx.fcitx5.android.input.dependency.theme
import org.fcitx.fcitx5.android.input.wm.InputWindow
import org.fcitx.fcitx5.android.input.wm.InputWindowManager
import org.fcitx.fcitx5.android.utils.alpha
import org.mechdancer.dependency.manager.must
import splitties.dimensions.dp
import splitties.views.backgroundColor

class StatusAreaWindow : InputWindow.ExtendedInputWindow<StatusAreaWindow>(),
    InputBroadcastReceiver {

    private val service: FcitxInputMethodService by manager.inputMethodService()
    private val fcitx: FcitxConnection by manager.fcitx()
    private val theme by manager.theme()
    private val windowManager: InputWindowManager by manager.must()
    private val echoVoice: EchoVoiceController by manager.must()

    private val prefs = AppPrefs.getInstance()
    private val editorInfoInspector by prefs.internal.editorInfoInspector
    private val toolbarPinnedIds = prefs.internal.toolbarPinnedIds
    private val toolbarShowLabels = prefs.keyboard.toolbarShowLabels
    private val keyBorder by ThemeManager.prefs.keyBorder

    override val title: String
        get() = context.getString(R.string.echo_toolbar_panel_title)

    override val returnButtonIcon: Int
        get() = R.drawable.ic_baseline_expand_less_24

    private var cachedActions: Array<Action> = emptyArray()
    private var allItems: List<EchoToolbarCatalog.ToolbarItem> = emptyList()
    private var pinnedIds: List<String> = emptyList()
    private var editMode: Boolean = false
    private var updateCollectJob: Job? = null
    var popupMenu: PopupMenu? = null

    private fun savePinnedIds(newIds: List<String>) {
        pinnedIds = newIds
        toolbarPinnedIds.setValue(EchoToolbarCatalog.serializePinnedIds(newIds))
        refreshEditLists()
    }

    private val normalGridAdapter = object : RecyclerView.Adapter<NormalTileHolder>() {
        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): NormalTileHolder {
            return NormalTileHolder(createTileView(showBadge = false))
        }

        override fun onBindViewHolder(holder: NormalTileHolder, position: Int) {
            val item = allItems[position]
            holder.bind(item, isPinned = false, showBadge = false)
            holder.itemView.setOnClickListener { anchor ->
                EchoToolbarCatalog.executeItem(
                    item = item,
                    anchor = anchor,
                    context = context,
                    service = service,
                    fcitx = fcitx,
                    windowManager = windowManager,
                    voiceController = echoVoice,
                    onPopupCreated = { menu ->
                        popupMenu?.dismiss()
                        popupMenu = menu
                    }
                )
            }
            holder.itemView.setOnLongClickListener {
                EchoToolbarCatalog.executeLongClick(item, service)
            }
        }

        override fun getItemCount(): Int = allItems.size
    }

    private var pinnedItems: List<EchoToolbarCatalog.ToolbarItem> = emptyList()

    private val pinnedStripAdapter = object : RecyclerView.Adapter<PinnedCapsuleHolder>() {
        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): PinnedCapsuleHolder {
            return PinnedCapsuleHolder(createPinnedCapsuleView())
        }

        override fun onBindViewHolder(holder: PinnedCapsuleHolder, position: Int) {
            val item = pinnedItems[position]
            holder.bind(item)
            holder.itemView.setOnClickListener {
                savePinnedIds(EchoToolbarCatalog.togglePinnedId(pinnedIds, item.id))
            }
        }

        override fun getItemCount(): Int = pinnedItems.size
    }

    private val editAllGridAdapter = object : RecyclerView.Adapter<NormalTileHolder>() {
        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): NormalTileHolder {
            return NormalTileHolder(createTileView(showBadge = true))
        }

        override fun onBindViewHolder(holder: NormalTileHolder, position: Int) {
            val item = allItems[position]
            val pinned = item.id in pinnedIds
            holder.bind(item, isPinned = pinned, showBadge = true)
            holder.itemView.setOnClickListener {
                savePinnedIds(EchoToolbarCatalog.togglePinnedId(pinnedIds, item.id))
            }
        }

        override fun getItemCount(): Int = allItems.size
    }

    private val normalGridView by lazy {
        RecyclerView(context).apply {
            layoutManager = GridLayoutManager(context, 5)
            adapter = normalGridAdapter
            setPadding(context.dp(4), context.dp(4), context.dp(4), context.dp(4))
            clipToPadding = false
        }
    }

    private val pinnedEmptyHint by lazy {
        TextView(context).apply {
            text = context.getString(R.string.echo_toolbar_pinned_empty)
            textSize = 12f
            setTextColor(theme.candidateCommentColor)
            gravity = Gravity.CENTER_VERTICAL
            setPadding(context.dp(12), context.dp(6), context.dp(12), context.dp(6))
            visibility = View.GONE
        }
    }

    private val pinnedStripRecycler by lazy {
        RecyclerView(context).apply {
            layoutManager = LinearLayoutManager(context, LinearLayoutManager.HORIZONTAL, false)
            adapter = pinnedStripAdapter
            setPadding(context.dp(8), context.dp(4), context.dp(8), context.dp(4))
            clipToPadding = false
            overScrollMode = View.OVER_SCROLL_IF_CONTENT_SCROLLS
            ItemTouchHelper(object : ItemTouchHelper.SimpleCallback(
                ItemTouchHelper.LEFT or ItemTouchHelper.RIGHT,
                0
            ) {
                override fun onMove(
                    recyclerView: RecyclerView,
                    viewHolder: RecyclerView.ViewHolder,
                    target: RecyclerView.ViewHolder
                ): Boolean {
                    val from = viewHolder.bindingAdapterPosition
                    val to = target.bindingAdapterPosition
                    if (from == RecyclerView.NO_POSITION || to == RecyclerView.NO_POSITION) return false
                    if (from !in pinnedItems.indices || to !in pinnedItems.indices) return false
                    val fromIdIndex = pinnedIds.indexOf(pinnedItems[from].id)
                    val toIdIndex = pinnedIds.indexOf(pinnedItems[to].id)
                    if (fromIdIndex < 0 || toIdIndex < 0) return false
                    pinnedIds = EchoToolbarCatalog.movePinnedId(pinnedIds, fromIdIndex, toIdIndex)
                    pinnedItems = EchoToolbarCatalog.resolvePinnedItems(allItems, pinnedIds)
                    pinnedStripAdapter.notifyItemMoved(from, to)
                    toolbarPinnedIds.setValue(EchoToolbarCatalog.serializePinnedIds(pinnedIds))
                    return true
                }

                override fun onSwiped(viewHolder: RecyclerView.ViewHolder, direction: Int) {}
            }).attachToRecyclerView(this)
        }
    }

    private val editAllGridView by lazy {
        RecyclerView(context).apply {
            layoutManager = GridLayoutManager(context, 5)
            adapter = editAllGridAdapter
            setPadding(context.dp(4), context.dp(2), context.dp(4), context.dp(4))
            clipToPadding = false
        }
    }

    private val editContainer by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            setPadding(0, context.dp(2), 0, 0)
            addView(
                FrameLayout(context).apply {
                    addView(
                        pinnedStripRecycler,
                        FrameLayout.LayoutParams(
                            FrameLayout.LayoutParams.MATCH_PARENT,
                            context.dp(38)
                        )
                    )
                    addView(
                        pinnedEmptyHint,
                        FrameLayout.LayoutParams(
                            FrameLayout.LayoutParams.MATCH_PARENT,
                            context.dp(38)
                        )
                    )
                },
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    context.dp(38)
                )
            )
            addView(
                View(context).apply {
                    setBackgroundColor(theme.dividerColor)
                },
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    maxOf(1, context.dp(1))
                ).apply {
                    marginStart = context.dp(10)
                    marginEnd = context.dp(10)
                    topMargin = context.dp(4)
                    bottomMargin = context.dp(4)
                }
            )
            addView(
                editAllGridView,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    0,
                    1f
                )
            )
        }
    }

    private val updateBannerTitle by lazy {
        TextView(context).apply {
            textSize = 12.5f
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(theme.keyTextColor)
            maxLines = 1
        }
    }

    private val updateBanner by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            visibility = View.GONE
            setPadding(context.dp(12), context.dp(6), context.dp(8), context.dp(6))
            background = GradientDrawable().apply {
                cornerRadius = context.dp(10f)
                setColor(theme.keyBackgroundColor)
                setStroke(maxOf(1, context.dp(1)), theme.dividerColor)
            }
            addView(
                ImageView(context).apply {
                    setImageResource(R.drawable.ic_baseline_download_24)
                    imageTintList = ColorStateList.valueOf(theme.genericActiveBackgroundColor)
                },
                LinearLayout.LayoutParams(context.dp(16), context.dp(16)).apply {
                    marginEnd = context.dp(6)
                }
            )
            addView(
                updateBannerTitle,
                LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            )
            addView(
                TextView(context).apply {
                    text = context.getString(R.string.echo_update_one_tap)
                    textSize = 12f
                    setTypeface(typeface, Typeface.BOLD)
                    setTextColor(theme.genericActiveForegroundColor)
                    setPadding(context.dp(10), context.dp(4), context.dp(10), context.dp(4))
                    background = GradientDrawable().apply {
                        cornerRadius = context.dp(999f)
                        setColor(theme.genericActiveBackgroundColor)
                    }
                    setOnClickListener {
                        service.requestHideSelf(0)
                        val intent = Intent(context, MainActivity::class.java).apply {
                            action = Intent.ACTION_RUN
                            putExtra(MainActivity.EXTRA_START_UPDATE, true)
                            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        }
                        context.startActivity(intent)
                    }
                },
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply { marginEnd = context.dp(4) }
            )
            addView(
                TextView(context).apply {
                    text = "隐藏"
                    textSize = 11.5f
                    setTextColor(theme.candidateCommentColor)
                    setPadding(context.dp(6), context.dp(2), context.dp(4), context.dp(2))
                    setOnClickListener {
                        EchoUpdateManager.availableUpdate.value?.let {
                            EchoUpdateManager.skipVersion(it.versionCode)
                        }
                    }
                }
            )
        }
    }

    private val normalContainer by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            addView(
                updateBanner,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply {
                    marginStart = context.dp(8)
                    marginEnd = context.dp(8)
                    topMargin = context.dp(6)
                    bottomMargin = context.dp(2)
                }
            )
            addView(
                normalGridView,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    0,
                    1f
                )
            )
        }
    }

    private fun refreshUpdateBanner(upd: EchoUpdateManager.AvailableUpdate?) {
        if (upd != null && !editMode) {
            val ready = EchoUpdateManager.downloadedReadyVersionCode.value == upd.versionCode
            updateBannerTitle.text = if (ready) {
                "新版本 v${upd.versionName} 已下载就绪"
            } else {
                context.getString(R.string.echo_update_banner_title, upd.versionName)
            }
            updateBanner.visibility = View.VISIBLE
        } else {
            updateBanner.visibility = View.GONE
        }
    }

    val view: FrameLayout by lazy {
        FrameLayout(context).apply {
            if (!keyBorder) {
                backgroundColor = theme.barColor
            }
            addView(
                normalContainer,
                FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.MATCH_PARENT,
                    FrameLayout.LayoutParams.MATCH_PARENT
                )
            )
            addView(
                editContainer,
                FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.MATCH_PARENT,
                    FrameLayout.LayoutParams.MATCH_PARENT
                )
            )
        }
    }

    private val editModeButton by lazy {
        createBarCapsuleButton(
            text = context.getString(R.string.echo_toolbar_edit),
            iconRes = R.drawable.ic_baseline_edit_24,
            accent = false
        ) {
            setEditMode(true)
        }
    }

    private val showLabelsToggleText by lazy {
        TextView(context).apply {
            text = context.getString(R.string.echo_toolbar_label_chip)
            textSize = 12f
        }
    }

    private val showLabelsToggleButton by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            isClickable = true
            isFocusable = true
            setPadding(context.dp(10), 0, context.dp(10), 0)
            addView(showLabelsToggleText)
            setOnClickListener {
                toolbarShowLabels.setValue(!toolbarShowLabels.getValue())
                updateShowLabelsToggleStyle()
            }
            visibility = View.GONE
        }
    }

    private fun updateShowLabelsToggleStyle() {
        val enabled = toolbarShowLabels.getValue()
        val fill = if (enabled) theme.genericActiveBackgroundColor else theme.keyBackgroundColor
        val fg = if (enabled) theme.genericActiveForegroundColor else theme.keyTextColor
        val stroke = if (enabled) theme.genericActiveBackgroundColor else theme.dividerColor
        showLabelsToggleButton.background = EchoToolbarCatalog.createCapsuleBackground(
            context,
            fillColor = fill,
            strokeColor = stroke,
            rippleColor = theme.keyPressHighlightColor
        )
        showLabelsToggleText.setTextColor(fg)
        showLabelsToggleText.setTypeface(null, if (enabled) Typeface.BOLD else Typeface.NORMAL)
    }

    private val resetButton by lazy {
        createBarCapsuleButton(
            text = context.getString(R.string.echo_toolbar_reset),
            iconRes = 0,
            accent = false
        ) {
            savePinnedIds(EchoToolbarCatalog.parsePinnedIds(EchoToolbarCatalog.DEFAULT_PINNED_IDS))
        }.apply {
            visibility = View.GONE
        }
    }

    private val doneButton by lazy {
        createBarCapsuleButton(
            text = context.getString(R.string.echo_toolbar_done),
            iconRes = R.drawable.ic_baseline_done_24,
            accent = true
        ) {
            setEditMode(false)
        }.apply {
            visibility = View.GONE
        }
    }

    private val barExtension by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            addView(
                showLabelsToggleButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(32)
                ).apply { marginEnd = context.dp(6) }
            )
            addView(
                resetButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(32)
                ).apply { marginEnd = context.dp(6) }
            )
            addView(
                editModeButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(32)
                )
            )
            addView(
                doneButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(32)
                )
            )
        }
    }

    private fun setEditMode(enabled: Boolean) {
        editMode = enabled
        normalContainer.visibility = if (enabled) View.GONE else View.VISIBLE
        editContainer.visibility = if (enabled) View.VISIBLE else View.GONE
        refreshUpdateBanner(EchoUpdateManager.availableUpdate.value)
        editModeButton.visibility = if (enabled) View.GONE else View.VISIBLE
        showLabelsToggleButton.visibility = if (enabled) View.VISIBLE else View.GONE
        resetButton.visibility = if (enabled) View.VISIBLE else View.GONE
        doneButton.visibility = if (enabled) View.VISIBLE else View.GONE
        if (enabled) {
            updateShowLabelsToggleStyle()
            pinnedIds = EchoToolbarCatalog.parsePinnedIds(toolbarPinnedIds.getValue())
            refreshEditLists()
        }
    }

    @SuppressLint("NotifyDataSetChanged")
    private fun refreshAllLists() {
        allItems = EchoToolbarCatalog.buildAllItems(
            context,
            cachedActions,
            includeEditorInfo = editorInfoInspector
        )
        pinnedIds = EchoToolbarCatalog.parsePinnedIds(toolbarPinnedIds.getValue())
        normalGridAdapter.notifyDataSetChanged()
        refreshEditLists()
    }

    @SuppressLint("NotifyDataSetChanged")
    private fun refreshEditLists() {
        pinnedItems = EchoToolbarCatalog.resolvePinnedItems(allItems, pinnedIds)
        pinnedStripAdapter.notifyDataSetChanged()
        pinnedEmptyHint.visibility = if (pinnedItems.isEmpty()) View.VISIBLE else View.GONE
        pinnedStripRecycler.visibility = if (pinnedItems.isEmpty()) View.INVISIBLE else View.VISIBLE
        editAllGridAdapter.notifyDataSetChanged()
    }

    override fun onStatusAreaUpdate(actions: Array<Action>) {
        cachedActions = actions
        refreshAllLists()
    }

    override fun onCreateView() = view

    override fun onCreateBarExtension() = barExtension

    override fun onAttached() {
        EchoUpdateManager.ensureInitialized(context)
        setEditMode(false)
        refreshAllLists()
        updateCollectJob?.cancel()
        updateCollectJob = service.lifecycleScope.launch {
            launch {
                EchoUpdateManager.availableUpdate.collect { upd ->
                    refreshUpdateBanner(upd)
                }
            }
            launch {
                EchoUpdateManager.downloadedReadyVersionCode.collect {
                    refreshUpdateBanner(EchoUpdateManager.availableUpdate.value)
                }
            }
        }
        fcitx.launchOnReady {
            val data = it.statusArea()
            service.lifecycleScope.launch {
                onStatusAreaUpdate(data)
            }
        }
    }

    override fun onDetached() {
        updateCollectJob?.cancel()
        updateCollectJob = null
        popupMenu?.dismiss()
        popupMenu = null
    }

    private fun createBarCapsuleButton(
        text: String,
        iconRes: Int,
        accent: Boolean,
        onClick: () -> Unit
    ): View {
        val fill = if (accent) theme.genericActiveBackgroundColor else theme.keyBackgroundColor
        val iconFg = if (accent) theme.genericActiveForegroundColor else theme.keyTextColor
        val textFg = if (accent) theme.genericActiveForegroundColor else theme.keyTextColor
        val stroke = if (accent) theme.genericActiveBackgroundColor else theme.dividerColor
        return LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            isClickable = true
            isFocusable = true
            setPadding(context.dp(10), 0, context.dp(10), 0)
            background = EchoToolbarCatalog.createCapsuleBackground(
                context,
                fillColor = fill,
                strokeColor = stroke,
                rippleColor = theme.keyPressHighlightColor
            )
            if (iconRes != 0) {
                addView(
                    ImageView(context).apply {
                        setImageResource(iconRes)
                        imageTintList = ColorStateList.valueOf(iconFg)
                    },
                    LinearLayout.LayoutParams(context.dp(15), context.dp(15)).apply {
                        marginEnd = context.dp(4)
                    }
                )
            }
            addView(TextView(context).apply {
                this.text = text
                textSize = 12f
                setTextColor(textFg)
                setTypeface(typeface, if (accent) Typeface.BOLD else Typeface.NORMAL)
            })
            setOnClickListener { onClick() }
        }
    }

    private fun createTileView(showBadge: Boolean): TileViews {
        val root = FrameLayout(context).apply {
            layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, context.dp(62))
            setPadding(context.dp(2), context.dp(2), context.dp(2), context.dp(2))
        }
        val iconCircle = FrameLayout(context).apply {
            background = EchoToolbarCatalog.createCapsuleBackground(
                context,
                fillColor = theme.keyBackgroundColor,
                strokeColor = theme.dividerColor,
                rippleColor = theme.keyPressHighlightColor
            )
        }
        val iconView = ImageView(context).apply {
            scaleType = ImageView.ScaleType.CENTER_INSIDE
        }
        val textIconView = TextView(context).apply {
            textSize = 14f
            setTypeface(typeface, Typeface.BOLD)
            gravity = Gravity.CENTER
            visibility = View.GONE
        }
        iconCircle.addView(
            iconView,
            FrameLayout.LayoutParams(context.dp(19), context.dp(19), Gravity.CENTER)
        )
        iconCircle.addView(
            textIconView,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.CENTER
            )
        )
        val badgeView = TextView(context).apply {
            textSize = 9.5f
            setTypeface(typeface, Typeface.BOLD)
            gravity = Gravity.CENTER
            visibility = if (showBadge) View.VISIBLE else View.GONE
        }
        val iconHolder = FrameLayout(context).apply {
            addView(
                iconCircle,
                FrameLayout.LayoutParams(context.dp(36), context.dp(36), Gravity.CENTER)
            )
            addView(
                badgeView,
                FrameLayout.LayoutParams(context.dp(15), context.dp(15), Gravity.TOP or Gravity.END)
            )
        }
        val labelView = TextView(context).apply {
            textSize = 10.5f
            includeFontPadding = false
            maxLines = 1
            gravity = Gravity.CENTER
            setTextColor(theme.keyTextColor)
        }
        val col = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            addView(iconHolder, LinearLayout.LayoutParams(context.dp(42), context.dp(38)))
            addView(
                labelView,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply { topMargin = context.dp(2) }
            )
        }
        root.addView(
            col,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT
            )
        )
        return TileViews(root, iconCircle, iconView, textIconView, badgeView, labelView)
    }

    private data class TileViews(
        val root: FrameLayout,
        val iconCircle: FrameLayout,
        val iconView: ImageView,
        val textIconView: TextView,
        val badgeView: TextView,
        val labelView: TextView
    )

    private inner class NormalTileHolder(private val views: TileViews) :
        RecyclerView.ViewHolder(views.root) {
        fun bind(item: EchoToolbarCatalog.ToolbarItem, isPinned: Boolean, showBadge: Boolean) {
            val active = if (showBadge) isPinned else item.active
            val fill = if (active) theme.genericActiveBackgroundColor else theme.keyBackgroundColor
            val fg = if (active) theme.genericActiveForegroundColor else theme.keyTextColor
            val stroke = if (active) theme.genericActiveBackgroundColor else theme.dividerColor
            views.iconCircle.background = EchoToolbarCatalog.createCapsuleBackground(
                context,
                fillColor = fill,
                strokeColor = stroke,
                rippleColor = theme.keyPressHighlightColor
            )
            if (item.icon != 0) {
                views.iconView.visibility = View.VISIBLE
                views.textIconView.visibility = View.GONE
                views.iconView.setImageResource(item.icon)
                views.iconView.imageTintList = ColorStateList.valueOf(fg)
            } else {
                views.iconView.visibility = View.GONE
                views.textIconView.visibility = View.VISIBLE
                views.textIconView.text = item.label.take(1)
                views.textIconView.setTextColor(fg)
            }
            views.labelView.text = item.label
            if (showBadge) {
                views.badgeView.visibility = View.VISIBLE
                views.badgeView.text = if (isPinned) "✓" else "+"
                views.badgeView.setTextColor(
                    if (isPinned) theme.genericActiveForegroundColor else theme.altKeyTextColor
                )
                views.badgeView.background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(
                        if (isPinned) theme.genericActiveBackgroundColor else theme.altKeyBackgroundColor
                    )
                }
            } else {
                views.badgeView.visibility = View.GONE
            }
        }
    }

    private fun createPinnedCapsuleView(): PinnedCapsuleViews {
        val pill = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            isClickable = true
            isFocusable = true
            setPadding(context.dp(10), 0, context.dp(8), 0)
            layoutParams = RecyclerView.LayoutParams(
                RecyclerView.LayoutParams.WRAP_CONTENT,
                context.dp(28)
            ).apply {
                marginEnd = context.dp(5)
            }
            background = EchoToolbarCatalog.createCapsuleBackground(
                context,
                fillColor = theme.keyBackgroundColor,
                strokeColor = theme.dividerColor,
                rippleColor = theme.keyPressHighlightColor
            )
        }
        val icon = ImageView(context).apply {
            scaleType = ImageView.ScaleType.FIT_CENTER
        }
        val label = TextView(context).apply {
            textSize = 12f
            maxLines = 1
            setTextColor(theme.keyTextColor)
        }
        val remove = TextView(context).apply {
            text = "×"
            textSize = 14f
            setTextColor(theme.candidateCommentColor)
            setPadding(context.dp(5), 0, context.dp(2), 0)
        }
        pill.addView(icon, LinearLayout.LayoutParams(context.dp(15), context.dp(15)).apply {
            marginEnd = context.dp(4)
        })
        pill.addView(label)
        pill.addView(remove)
        return PinnedCapsuleViews(pill, icon, label)
    }

    private data class PinnedCapsuleViews(
        val root: LinearLayout,
        val icon: ImageView,
        val label: TextView
    )

    private inner class PinnedCapsuleHolder(private val views: PinnedCapsuleViews) :
        RecyclerView.ViewHolder(views.root) {
        fun bind(item: EchoToolbarCatalog.ToolbarItem) {
            if (item.icon != 0) {
                views.icon.visibility = View.VISIBLE
                views.icon.setImageResource(item.icon)
                views.icon.imageTintList = ColorStateList.valueOf(theme.keyTextColor)
            } else {
                views.icon.visibility = View.GONE
            }
            views.label.text = item.label
        }
    }
}
