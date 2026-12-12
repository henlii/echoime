/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2023 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.input.keyboard

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.Rect
import android.graphics.Typeface
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.Drawable
import android.graphics.drawable.InsetDrawable
import android.graphics.drawable.RippleDrawable
import android.graphics.drawable.StateListDrawable
import android.util.TypedValue
import android.view.View
import android.widget.ImageView
import androidx.annotation.ColorInt
import androidx.annotation.DrawableRes
import androidx.annotation.FloatRange
import androidx.constraintlayout.widget.ConstraintLayout
import androidx.core.view.updateLayoutParams
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.theme.Theme
import org.fcitx.fcitx5.android.data.theme.ThemeManager
import org.fcitx.fcitx5.android.data.theme.ThemePrefs.PunctuationPosition
import org.fcitx.fcitx5.android.input.AutoScaleTextView
import org.fcitx.fcitx5.android.input.keyboard.KeyDef.Appearance.Border
import org.fcitx.fcitx5.android.input.keyboard.KeyDef.Appearance.Variant
import org.fcitx.fcitx5.android.utils.alpha
import org.fcitx.fcitx5.android.utils.styledFloat
import org.fcitx.fcitx5.android.utils.unset
import splitties.dimensions.dp
import splitties.views.dsl.constraintlayout.centerHorizontally
import splitties.views.dsl.constraintlayout.centerInParent
import splitties.views.dsl.constraintlayout.constraintLayout
import splitties.views.dsl.constraintlayout.lParams
import splitties.views.dsl.constraintlayout.parentId
import splitties.views.dsl.core.add
import splitties.views.dsl.core.imageView
import splitties.views.dsl.core.lParams
import splitties.views.dsl.core.matchParent
import splitties.views.dsl.core.view
import splitties.views.dsl.core.wrapContent
import splitties.views.existingOrNewId
import splitties.views.imageResource
import splitties.views.padding
import kotlin.math.min
import kotlin.math.roundToInt

abstract class KeyView(ctx: Context, val theme: Theme, val def: KeyDef.Appearance) :
    CustomGestureView(ctx) {

    val bordered: Boolean
    val borderStroke: Boolean
    val rippled: Boolean
    val radius: Float
    val hMargin: Int
    val vMargin: Int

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
        hMargin = if (def.margin) dp(hMarginPref.getValue()) else 0
        vMargin = if (def.margin) dp(vMarginPref.getValue()) else 0
    }

    private val cachedLocation = intArrayOf(0, 0)
    private val cachedBounds = Rect()
    private var boundsValid = false
    val bounds: Rect
        get() = cachedBounds.also {
            if (!boundsValid) updateBounds()
        }

    /**
     * KeyView content left margin, in percentage of parent width
     */
    @FloatRange(0.0, 1.0)
    var layoutMarginLeft = 0f

    /**
     * KeyView content right margin, in percentage of parent width
     */
    @FloatRange(0.0, 1.0)
    var layoutMarginRight = 0f

    /**
     * [KeyView] contains 2 parts: `TouchEventView` and `AppearanceView`.
     *
     * `TouchEventView` is the outer [CustomGestureView] that handles touch events.
     *
     * `AppearanceView` in the inner [ConstraintLayout], it can be smaller than its parent,
     * and holds the [bounds] for popup.
     */
    protected val appearanceView = constraintLayout {
        // sync any state from parent
        isDuplicateParentStateEnabled = true
    }

    init {
        // trigger setEnabled(true)
        isEnabled = true
        isClickable = true
        isHapticFeedbackEnabled = false
        if (def.viewId > 0) {
            id = def.viewId
        }
        // key border
        if ((bordered && def.border != Border.Off) || def.border == Border.On) {
            applyKeyBackground(def.variant)
            // foreground: press highlight or ripple
            setupPressHighlight()
        } else {
            // normal press highlight for keys without special background
            // special background is handled in `onSizeChanged()`
            if (def.border != Border.Special) {
                setupPressHighlight()
            }
        }
        add(appearanceView, lParams(matchParent, matchParent))
    }

    fun applyKeyBackground(variant: Variant) {
        if (!((bordered && def.border != Border.Off) || def.border == Border.On)) return
        val bkgColor = when (variant) {
            Variant.Normal, Variant.AltForeground -> theme.keyBackgroundColor
            Variant.Alternative -> theme.altKeyBackgroundColor
            Variant.Accent -> theme.accentKeyBackgroundColor
        }
        val borderOrShadowWidth = dp(1)
        appearanceView.background = if (borderStroke) borderedKeyBackgroundDrawable(
            bkgColor, theme.keyShadowColor,
            radius, borderOrShadowWidth, hMargin, vMargin
        ) else shadowedKeyBackgroundDrawable(
            bkgColor, theme.keyShadowColor,
            radius, borderOrShadowWidth, hMargin, vMargin
        )
    }

    private fun setupPressHighlight(mask: Drawable? = null) {
        appearanceView.foreground = if (rippled) {
            RippleDrawable(
                ColorStateList.valueOf(theme.keyPressHighlightColor), null,
                // ripple should be masked with an opaque color
                mask ?: highlightMaskDrawable(Color.WHITE)
            )
        } else if (bordered && borderStroke) {
            StateListDrawable().apply {
                addState(
                    intArrayOf(android.R.attr.state_pressed),
                    borderedKeyBackgroundDrawable(
                        Color.TRANSPARENT, theme.keyShadowColor,
                        radius, dp(2), hMargin, vMargin
                    )
                )
            }
        } else {
            StateListDrawable().apply {
                addState(
                    intArrayOf(android.R.attr.state_pressed),
                    // use mask drawable as highlight directly
                    mask ?: highlightMaskDrawable(theme.keyPressHighlightColor)
                )
            }
        }
    }

    private fun highlightMaskDrawable(@ColorInt color: Int): Drawable {
        return if (bordered) insetRadiusDrawable(hMargin, vMargin, radius, color)
        else InsetDrawable(ColorDrawable(color), hMargin, vMargin, hMargin, vMargin)
    }

    override fun setEnabled(enabled: Boolean) {
        super.setEnabled(enabled)
        appearanceView.alpha = if (enabled) 1f else styledFloat(android.R.attr.disabledAlpha)
    }

    fun updateBounds() {
        val (x, y) = cachedLocation.also { appearanceView.getLocationInWindow(it) }
        cachedBounds.set(x, y, x + appearanceView.width, y + appearanceView.height)
        boundsValid = true
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        boundsValid = false
        if (layoutMarginLeft != 0f || layoutMarginRight != 0f) {
            val w = right - left
            val h = bottom - top
            val layoutWidth = (w * (1f - layoutMarginLeft - layoutMarginRight)).roundToInt()
            val lp = appearanceView.layoutParams as LayoutParams
            lp.leftMargin = (w * layoutMarginLeft).roundToInt()
            lp.rightMargin = (w * layoutMarginRight).roundToInt()
            // sets `measuredWidth` and `measuredHeight` of `AppearanceView`
            // https://developer.android.com/guide/topics/ui/how-android-draws#measure
            appearanceView.measure(
                MeasureSpec.makeMeasureSpec(layoutWidth, MeasureSpec.EXACTLY),
                MeasureSpec.makeMeasureSpec(h, MeasureSpec.EXACTLY)
            )
        }
        super.onLayout(changed, left, top, right, bottom)
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        if (bordered) return
        when (def.viewId) {
            R.id.button_space -> {
                val bkgRadius = dp(3f)
                val minHeight = dp(26)
                val hInset = dp(10)
                val vInset = if (h < minHeight) 0 else min((h - minHeight) / 2, dp(16))
                appearanceView.background = insetRadiusDrawable(
                    hInset, vInset, bkgRadius, theme.spaceBarColor
                )
                // InsetDrawable sets padding to container view; remove padding to prevent text from bing clipped
                appearanceView.padding = 0
                // apply press highlight for background area
                setupPressHighlight(
                    insetRadiusDrawable(
                        hInset, vInset, bkgRadius,
                        if (rippled) Color.WHITE else theme.keyPressHighlightColor
                    )
                )
            }
            R.id.button_return -> {
                if (this is ImageKeyView) {
                    val drawableSize = min(min(w, h), dp(35))
                    val hInset = (w - drawableSize) / 2
                    val vInset = (h - drawableSize) / 2
                    appearanceView.background = insetOvalDrawable(
                        hInset, vInset, theme.accentKeyBackgroundColor
                    )
                    appearanceView.padding = 0
                    setupPressHighlight(
                        insetOvalDrawable(
                            hInset, vInset, if (rippled) Color.WHITE else theme.keyPressHighlightColor
                        )
                    )
                } else {
                    val hInset = dp(4)
                    val vInset = dp(6)
                    val bkgRadius = dp(7f)
                    appearanceView.background = insetRadiusDrawable(
                        hInset, vInset, bkgRadius, theme.altKeyBackgroundColor
                    )
                    appearanceView.padding = 0
                    setupPressHighlight(
                        insetRadiusDrawable(
                            hInset, vInset, bkgRadius,
                            if (rippled) Color.WHITE else theme.keyPressHighlightColor
                        )
                    )
                }
            }
        }
    }
}

@SuppressLint("ViewConstructor")
open class TextKeyView(ctx: Context, theme: Theme, def: KeyDef.Appearance.Text) :
    KeyView(ctx, theme, def) {
    val mainText = view(::AutoScaleTextView) {
        isClickable = false
        isFocusable = false
        background = null
        text = def.displayText
        setTextSize(TypedValue.COMPLEX_UNIT_DIP, def.textSize)
        textDirection = View.TEXT_DIRECTION_FIRST_STRONG_LTR
        // keep original typeface, apply textStyle only
        setTypeface(typeface, def.textStyle)
        setTextColor(
            when (def.variant) {
                Variant.Normal -> theme.keyTextColor
                Variant.AltForeground, Variant.Alternative -> theme.altKeyTextColor
                Variant.Accent -> theme.accentKeyTextColor
            }
        )
    }

    val centerIcon: ImageView? = if (def.centerIconRes != 0) {
        imageView {
            isClickable = false
            isFocusable = false
            imageTintList = ColorStateList.valueOf(theme.candidateCommentColor)
            imageResource = def.centerIconRes
        }
    } else null

    val topRightHintText: AutoScaleTextView? = if (def.topRightHint.isNotEmpty()) {
        view(::AutoScaleTextView) {
            isClickable = false
            isFocusable = false
            background = null
            text = def.topRightHint
            setTextSize(TypedValue.COMPLEX_UNIT_DIP, 10.5f)
            setTypeface(typeface, Typeface.NORMAL)
            textDirection = View.TEXT_DIRECTION_FIRST_STRONG_LTR
            setTextColor(theme.keyTextColor.alpha(if (theme.isDark) 0.42f else 0.34f))
        }
    } else null

    init {
        appearanceView.apply {
            add(mainText, lParams(wrapContent, wrapContent) {
                centerInParent()
            })
            centerIcon?.let { icon ->
                add(icon, lParams(dp(20), dp(20)) {
                    centerInParent()
                })
                mainText.visibility = View.GONE
            }
            topRightHintText?.let { hint ->
                add(hint, lParams(wrapContent, wrapContent) {
                    topToTop = parentId
                    topMargin = vMargin + dp(2)
                    rightToRight = parentId
                    rightMargin = hMargin + dp(5)
                })
            }
        }
    }

    fun showCenterIcon(show: Boolean) {
        val icon = centerIcon ?: return
        icon.visibility = if (show) View.VISIBLE else View.GONE
        mainText.visibility = if (show) View.GONE else View.VISIBLE
    }
}

@SuppressLint("ViewConstructor")
class AltTextKeyView(ctx: Context, theme: Theme, def: KeyDef.Appearance.AltText) :
    TextKeyView(ctx, theme, def) {
    val altText = view(::AutoScaleTextView) {
        isClickable = false
        isFocusable = false
        // TODO hardcoded alt text size
        setTextSize(TypedValue.COMPLEX_UNIT_DIP, 10.666667f)
        setTypeface(typeface, Typeface.BOLD)
        text = def.altText
        textDirection = View.TEXT_DIRECTION_FIRST_STRONG_LTR
        setTextColor(
            when (def.variant) {
                Variant.Normal, Variant.AltForeground, Variant.Alternative -> theme.altKeyTextColor
                Variant.Accent -> theme.accentKeyTextColor
            }
        )
    }

    init {
        appearanceView.apply {
            add(altText, lParams(wrapContent, wrapContent))
        }
        applyLayout(resources.configuration.orientation)
    }

    private fun softHintColor(): Int =
        theme.keyTextColor.alpha(if (theme.isDark) 0.42f else 0.34f)

    private fun applyTopRightAltTextPosition() {
        altText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.FontMetrics
        mainText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.FontMetrics
        mainText.updateLayoutParams<ConstraintLayout.LayoutParams> {
            // reset
            topMargin = 0
            bottomToTop = unset
            // set
            topToTop = parentId
            bottomToBottom = parentId
        }
        altText.setTextSize(TypedValue.COMPLEX_UNIT_DIP, 10.5f)
        altText.setTypeface(altText.typeface, Typeface.NORMAL)
        altText.setTextColor(softHintColor())
        altText.visibility = View.VISIBLE
        altText.updateLayoutParams<ConstraintLayout.LayoutParams> {
            // reset
            bottomToBottom = unset; bottomToTop = unset; bottomMargin = 0
            // set
            topToTop = parentId; topMargin = vMargin + dp(2)
            leftToLeft = unset
            rightToRight = parentId; rightMargin = hMargin + dp(5)
        }
    }

    private fun applyTopCenterAltTextPosition(isPunctuationKey: Boolean = false) {
        appearanceView.clipChildren = false
        altText.includeFontPadding = false
        mainText.includeFontPadding = false
        altText.setTextSize(TypedValue.COMPLEX_UNIT_DIP, if (isPunctuationKey) 14f else 9.5f)
        altText.setTypeface(altText.typeface, Typeface.NORMAL)
        altText.setTextColor(
            if (isPunctuationKey) {
                theme.keyTextColor.alpha(if (theme.isDark) 0.58f else 0.50f)
            } else {
                softHintColor()
            }
        )
        altText.visibility = View.VISIBLE

        if (isPunctuationKey) {
            altText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.TightGlyph
            mainText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.TightGlyph
            altText.updateLayoutParams<ConstraintLayout.LayoutParams> {
                bottomToBottom = unset; bottomMargin = 0
                leftMargin = 0; rightMargin = 0
                topToTop = parentId; topMargin = vMargin + dp(1)
                bottomToTop = mainText.existingOrNewId
                leftToLeft = parentId
                rightToRight = parentId
                verticalChainStyle = ConstraintLayout.LayoutParams.CHAIN_SPREAD
                verticalBias = 0.5f
            }
            mainText.updateLayoutParams<ConstraintLayout.LayoutParams> {
                topToTop = unset
                bottomToTop = unset
                leftMargin = 0; rightMargin = 0
                leftToLeft = parentId
                rightToRight = parentId
                topToBottom = altText.existingOrNewId; topMargin = 0
                bottomToBottom = parentId; bottomMargin = vMargin + dp(1)
            }
        } else {
            // 微信输入法风格：主字母落在键帽中间偏下，顶部数字/符号在主字母上方的空白区垂直居中
            altText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.TightGlyph
            mainText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.CapHeight
            mainText.updateLayoutParams<ConstraintLayout.LayoutParams> {
                topToBottom = unset
                bottomToTop = unset
                leftMargin = 0; rightMargin = 0
                leftToLeft = parentId
                rightToRight = parentId
                topToTop = parentId; topMargin = vMargin
                bottomToBottom = parentId; bottomMargin = vMargin
                verticalBias = 0.64f
            }
            altText.updateLayoutParams<ConstraintLayout.LayoutParams> {
                bottomToBottom = unset
                topToBottom = unset
                leftMargin = 0; rightMargin = 0
                leftToLeft = parentId
                rightToRight = parentId
                topToTop = parentId; topMargin = vMargin + dp(1)
                bottomToTop = mainText.existingOrNewId; bottomMargin = 0
                verticalBias = 0.5f
            }
        }
    }

    private fun applyDiagonalAltTextPosition() {
        altText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.FontMetrics
        mainText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.FontMetrics
        mainText.setTextSize(TypedValue.COMPLEX_UNIT_DIP, 16f)
        mainText.setTypeface(mainText.typeface, Typeface.BOLD)
        mainText.setTextColor(theme.keyTextColor)
        mainText.updateLayoutParams<ConstraintLayout.LayoutParams> {
            bottomToBottom = unset; bottomToTop = unset; topToBottom = unset
            rightToRight = unset; rightMargin = 0
            topToTop = parentId; topMargin = vMargin + dp(6)
            leftToLeft = parentId; leftMargin = hMargin + dp(7)
        }
        altText.setTextSize(TypedValue.COMPLEX_UNIT_DIP, 11f)
        altText.setTypeface(altText.typeface, Typeface.NORMAL)
        altText.setTextColor(theme.candidateCommentColor)
        altText.visibility = View.VISIBLE
        altText.updateLayoutParams<ConstraintLayout.LayoutParams> {
            topToTop = unset; bottomToTop = unset; topMargin = 0
            leftToLeft = unset; leftMargin = 0
            bottomToBottom = parentId; bottomMargin = vMargin + dp(6)
            rightToRight = parentId; rightMargin = hMargin + dp(7)
        }
    }

    private fun applyBottomAltTextPosition() {
        altText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.FontMetrics
        mainText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.FontMetrics
        mainText.updateLayoutParams<ConstraintLayout.LayoutParams> {
            // reset
            bottomToBottom = unset; topToBottom = unset
            // set
            topToTop = parentId; topMargin = vMargin
            bottomToTop = altText.existingOrNewId
        }
        altText.setTextColor(softHintColor())
        altText.visibility = View.VISIBLE
        altText.updateLayoutParams<ConstraintLayout.LayoutParams> {
            // reset
            topToTop = unset; bottomToTop = unset; topMargin = 0
            rightMargin = 0
            // set
            leftToLeft = parentId
            rightToRight = parentId
            bottomToBottom = parentId; bottomMargin = vMargin + dp(2)
        }
    }

    private fun applyNoAltTextPosition() {
        altText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.FontMetrics
        mainText.verticalBoundsMode = AutoScaleTextView.VerticalBoundsMode.FontMetrics
        mainText.updateLayoutParams<ConstraintLayout.LayoutParams> {
            // reset
            topMargin = 0
            bottomToTop = unset; topToBottom = unset
            // set
            topToTop = parentId
            bottomToBottom = parentId
        }
        altText.visibility = View.GONE
    }

    private fun applyLayout(orientation: Int) {
        val altDef = def as KeyDef.Appearance.AltText
        if (altDef.altDiagonal) {
            applyDiagonalAltTextPosition()
            return
        }
        if (altDef.altTopCentered) {
            applyTopCenterAltTextPosition(isPunctuationKey = true)
            return
        }
        if (altDef.altOnTop) {
            applyTopRightAltTextPosition()
            return
        }
        when (ThemeManager.prefs.punctuationPosition.getValue()) {
            PunctuationPosition.TopCenter -> applyTopCenterAltTextPosition(isPunctuationKey = false)
            PunctuationPosition.Bottom -> when (orientation) {
                Configuration.ORIENTATION_LANDSCAPE -> applyTopRightAltTextPosition()
                else -> applyBottomAltTextPosition()
            }
            PunctuationPosition.TopRight -> applyTopRightAltTextPosition()
            PunctuationPosition.None -> applyNoAltTextPosition()
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        if (ThemeManager.prefs.punctuationPosition.getValue() == PunctuationPosition.TopRight) {
            return
        }
        applyLayout(newConfig.orientation)
    }
}

@SuppressLint("ViewConstructor")
class ImageKeyView(ctx: Context, theme: Theme, def: KeyDef.Appearance.Image) :
    KeyView(ctx, theme, def) {
    val img = imageView { configure(theme, def.src, def.variant) }

    init {
        appearanceView.apply {
            add(img, lParams(wrapContent, wrapContent) {
                centerInParent()
            })
        }
    }
}

private fun ImageView.configure(theme: Theme, @DrawableRes src: Int, variant: Variant) = apply {
    isClickable = false
    isFocusable = false
    imageTintList = ColorStateList.valueOf(
        when (variant) {
            Variant.Normal -> theme.keyTextColor
            Variant.AltForeground, Variant.Alternative -> theme.altKeyTextColor
            Variant.Accent -> theme.accentKeyTextColor
        }
    )
    imageResource = src
}

@SuppressLint("ViewConstructor")
class ImageTextKeyView(ctx: Context, theme: Theme, def: KeyDef.Appearance.ImageText) :
    TextKeyView(ctx, theme, def) {
    val img = imageView {
        configure(theme, def.src, def.variant)
    }

    init {
        appearanceView.apply {
            add(img, lParams(dp(13), dp(13)))
        }
        mainText.updateLayoutParams<ConstraintLayout.LayoutParams> {
            centerHorizontally()
            bottomToBottom = parentId
            bottomMargin = vMargin + dp(4)
            topToTop = unset
        }
        img.updateLayoutParams<ConstraintLayout.LayoutParams> {
            centerHorizontally()
            topToTop = parentId
        }
        updateMargins(resources.configuration.orientation)
    }

    private fun updateMargins(orientation: Int) {
        when (orientation) {
            Configuration.ORIENTATION_LANDSCAPE -> {
                mainText.updateLayoutParams<ConstraintLayout.LayoutParams> {
                    bottomMargin = vMargin + dp(2)
                }
                img.updateLayoutParams<ConstraintLayout.LayoutParams> {
                    topMargin = vMargin + dp(4)
                }
            }
            else -> {
                mainText.updateLayoutParams<ConstraintLayout.LayoutParams> {
                    bottomMargin = vMargin + dp(4)
                }
                img.updateLayoutParams<ConstraintLayout.LayoutParams> {
                    topMargin = vMargin + dp(8)
                }
            }
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        updateMargins(newConfig.orientation)
    }
}
