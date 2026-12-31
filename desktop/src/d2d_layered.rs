/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 通用 Direct2D / DirectWrite 分层透明窗口渲染层（候选窗、光标旁中/英胶囊、悬浮状态栏共享）。
 */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// 根据光标坐标与显示器工作区计算分层浮窗左上角物理像素坐标（已扣除阴影外边距）。
pub fn place_popup_near_caret(
    caret_left: i32,
    caret_top: i32,
    caret_bottom: i32,
    card_w: i32,
    card_h: i32,
    shadow_pad: i32,
    work: WorkRect,
    gap: i32,
) -> (i32, i32) {
    let margin = 8;
    let mut card_x = caret_left;
    let mut card_y = caret_bottom + gap;

    if card_x + card_w > work.right - margin {
        card_x = work.right - margin - card_w;
    }
    if card_x < work.left + margin {
        card_x = work.left + margin;
    }

    if card_y + card_h > work.bottom - margin {
        card_y = caret_top - card_h - gap;
    }
    if card_y + card_h > work.bottom - margin {
        card_y = work.bottom - margin - card_h;
    }
    if card_y < work.top + margin {
        card_y = work.top + margin;
    }

    (card_x - shadow_pad, card_y - shadow_pad)
}

/// 将 Rime 返回的 UTF-8 字节偏移安全转换为 DirectWrite 所需的 UTF-16 码元偏移。
pub fn utf8_byte_offset_to_utf16(s: &str, byte_idx: usize) -> u32 {
    let mut clamped = byte_idx.min(s.len());
    while clamped > 0 && !s.is_char_boundary(clamped) {
        clamped -= 1;
    }
    s[..clamped].encode_utf16().count() as u32
}

/// 将 16-bit LE 单声道 PCM 块计算为归一化响度等级（0..=1000），供语音波形浮窗驱动实时动画。
pub fn compute_pcm16_rms_level(pcm: &[u8]) -> u32 {
    if pcm.len() < 2 {
        return 0;
    }
    let mut sum_sq: f64 = 0.0;
    let mut count = 0usize;
    for chunk in pcm.chunks_exact(2) {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]) as f64 / 32768.0;
        sum_sq += s * s;
        count += 1;
    }
    if count == 0 {
        return 0;
    }
    let rms = (sum_sq / count as f64).sqrt();
    // 人声常见 RMS 在 0.01..0.30，做非线性增益让波形视觉响应自然
    let boosted = (rms * 4.2).clamp(0.0, 1.0);
    (boosted * 1000.0).round() as u32
}

#[cfg(windows)]
pub mod win {
    use super::*;
    use echoime_core::ipc_protocol::CaretRect;
    use echoime_core::theme_tokens::ThemeTokens;
    use windows::core::{PCWSTR, w};
    use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
        D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
        D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_F,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
        ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT,
        D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
        D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
        D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_RENDER_TARGET_PROPERTIES,
        D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
        D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
        D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_WEIGHT, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
        DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
        DWRITE_WORD_WRAPPING_WRAP,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Gdi::{
        ClientToScreen, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC,
        GetMonitorInfoW, MonitorFromPoint, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
        HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetGUIThreadInfo, UpdateLayeredWindow, GUITHREADINFO, ULW_ALPHA,
    };
    use windows_numerics::{Matrix3x2, Vector2};

    const D2DERR_RECREATE_TARGET: i32 = 0x8899_000Cu32 as i32;

    pub fn argb_to_d2d(argb: u32) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: ((argb >> 16) & 0xFF) as f32 / 255.0,
            g: ((argb >> 8) & 0xFF) as f32 / 255.0,
            b: (argb & 0xFF) as f32 / 255.0,
            a: ((argb >> 24) & 0xFF) as f32 / 255.0,
        }
    }

    pub struct D2dContext {
        pub d2d_factory: ID2D1Factory,
        pub dwrite_factory: IDWriteFactory,
        pub dc_rt: ID2D1DCRenderTarget,
    }

    impl D2dContext {
        pub fn new() -> Result<Self, String> {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let d2d_factory: ID2D1Factory =
                    D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                        .map_err(|e| format!("D2D1CreateFactory 失败：{e}"))?;
                let dwrite_factory: IDWriteFactory =
                    DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                        .map_err(|e| format!("DWriteCreateFactory 失败：{e}"))?;
                let dc_rt = Self::create_dc_target(&d2d_factory)?;
                Ok(Self {
                    d2d_factory,
                    dwrite_factory,
                    dc_rt,
                })
            }
        }

        unsafe fn create_dc_target(factory: &ID2D1Factory) -> Result<ID2D1DCRenderTarget, String> {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            factory
                .CreateDCRenderTarget(&props)
                .map_err(|e| format!("CreateDCRenderTarget 失败：{e}"))
        }

        pub fn recreate_target(&mut self) -> Result<(), String> {
            unsafe {
                self.dc_rt = Self::create_dc_target(&self.d2d_factory)?;
            }
            Ok(())
        }
    }

    /// 缓存 32-bit 预乘 BGRA DIB 离屏画布，仅在尺寸变化时重建，Drop 时自动释放 GDI 句柄。
    pub struct LayeredSurface {
        mem_dc: HDC,
        bitmap: HBITMAP,
        old_obj: HGDIOBJ,
        width: i32,
        height: i32,
    }

    impl LayeredSurface {
        pub fn new() -> Self {
            Self {
                mem_dc: HDC::default(),
                bitmap: HBITMAP::default(),
                old_obj: HGDIOBJ::default(),
                width: 0,
                height: 0,
            }
        }

        fn release_resources(&mut self) {
            unsafe {
                if !self.mem_dc.is_invalid() {
                    if !self.old_obj.is_invalid() {
                        SelectObject(self.mem_dc, self.old_obj);
                        self.old_obj = HGDIOBJ::default();
                    }
                    if !self.bitmap.is_invalid() {
                        let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
                        self.bitmap = HBITMAP::default();
                    }
                    let _ = DeleteDC(self.mem_dc);
                    self.mem_dc = HDC::default();
                }
            }
            self.width = 0;
            self.height = 0;
        }

        fn ensure_size(&mut self, px_w: i32, px_h: i32) -> bool {
            let w = px_w.max(1);
            let h = px_h.max(1);
            if !self.mem_dc.is_invalid() && self.width == w && self.height == h {
                return true;
            }
            self.release_resources();
            unsafe {
                let screen_dc = GetDC(None);
                let mem_dc = CreateCompatibleDC(Some(screen_dc));
                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                bi.bmiHeader.biWidth = w;
                bi.bmiHeader.biHeight = -h; // top-down 32-bit BGRA
                bi.bmiHeader.biPlanes = 1;
                bi.bmiHeader.biBitCount = 32;
                bi.bmiHeader.biCompression = BI_RGB.0;
                let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
                let bmp = match CreateDIBSection(
                    Some(screen_dc),
                    &bi,
                    DIB_RGB_COLORS,
                    &mut bits,
                    None,
                    0,
                ) {
                    Ok(b) => b,
                    Err(_) => {
                        ReleaseDC(None, screen_dc);
                        if !mem_dc.is_invalid() {
                            let _ = DeleteDC(mem_dc);
                        }
                        return false;
                    }
                };
                ReleaseDC(None, screen_dc);
                if mem_dc.is_invalid() || bmp.is_invalid() {
                    if !bmp.is_invalid() {
                        let _ = DeleteObject(HGDIOBJ(bmp.0));
                    }
                    if !mem_dc.is_invalid() {
                        let _ = DeleteDC(mem_dc);
                    }
                    return false;
                }
                let old_obj = SelectObject(mem_dc, HGDIOBJ(bmp.0));
                self.mem_dc = mem_dc;
                self.bitmap = bmp;
                self.old_obj = old_obj;
                self.width = w;
                self.height = h;
                true
            }
        }

        pub fn render_layered<F>(
            &mut self,
            d2d: &mut D2dContext,
            hwnd: HWND,
            win_x: i32,
            win_y: i32,
            dip_w: f32,
            dip_h: f32,
            dpi: f32,
            alpha: u8,
            mut draw_fn: F,
        ) -> bool
        where
            F: FnMut(&ID2D1DCRenderTarget, &IDWriteFactory),
        {
            let scale = (dpi / 96.0).clamp(1.0, 4.0);
            let px_w = (dip_w * scale).ceil().max(1.0) as i32;
            let px_h = (dip_h * scale).ceil().max(1.0) as i32;
            if !self.ensure_size(px_w, px_h) {
                return false;
            }

            let bind_rc = RECT {
                left: 0,
                top: 0,
                right: px_w,
                bottom: px_h,
            };

            let mut rendered = false;
            for attempt in 0..2 {
                if unsafe { d2d.dc_rt.BindDC(self.mem_dc, &bind_rc) }.is_err() {
                    if attempt == 0 && d2d.recreate_target().is_ok() {
                        continue;
                    }
                    return false;
                }
                let end_res = unsafe {
                    let xform = Matrix3x2 {
                        M11: scale,
                        M12: 0.0,
                        M21: 0.0,
                        M22: scale,
                        M31: 0.0,
                        M32: 0.0,
                    };
                    d2d.dc_rt.BeginDraw();
                    d2d.dc_rt.SetTransform(&xform);
                    d2d.dc_rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    d2d.dc_rt
                        .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                    let clear = D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    };
                    d2d.dc_rt.Clear(Some(&clear));
                    draw_fn(&d2d.dc_rt, &d2d.dwrite_factory);
                    d2d.dc_rt.EndDraw(None, None)
                };

                match end_res {
                    Ok(()) => {
                        rendered = true;
                        break;
                    }
                    Err(e) if e.code().0 == D2DERR_RECREATE_TARGET && attempt == 0 => {
                        if d2d.recreate_target().is_err() {
                            return false;
                        }
                    }
                    Err(_) => return false,
                }
            }
            if !rendered {
                return false;
            }

            unsafe {
                let screen_dc = GetDC(None);
                let pt_dst = POINT { x: win_x, y: win_y };
                let size = SIZE {
                    cx: px_w,
                    cy: px_h,
                };
                let pt_src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: alpha,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let ok = UpdateLayeredWindow(
                    hwnd,
                    Some(screen_dc),
                    Some(&pt_dst),
                    Some(&size),
                    Some(self.mem_dc),
                    Some(&pt_src),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                )
                .is_ok();
                ReleaseDC(None, screen_dc);
                ok
            }
        }
    }

    impl Drop for LayeredSurface {
        fn drop(&mut self) {
            self.release_resources();
        }
    }

    pub fn make_brush(
        rt: &ID2D1DCRenderTarget,
        argb: u32,
    ) -> Option<ID2D1SolidColorBrush> {
        let color = argb_to_d2d(argb);
        unsafe { rt.CreateSolidColorBrush(&color, None).ok() }
    }

    /// 绘制 EchoIME F1 钴蓝圆形徽章 Logo（钴蓝圆底 + 居中白色四角星芒 + 双层对称声波弧）。
    pub fn draw_echo_logo(
        rt: &ID2D1DCRenderTarget,
        factory: &ID2D1Factory,
        cx: f32,
        cy: f32,
        r: f32,
    ) {
        // 1. 钴蓝圆形底盘 (#2563EB)
        if let Some(bg_brush) = make_brush(rt, 0xFF2563EB) {
            let ell = D2D1_ELLIPSE {
                point: Vector2 { X: cx, Y: cy },
                radiusX: r,
                radiusY: r,
            };
            unsafe {
                rt.FillEllipse(&ell, &bg_brush);
            }
        }

        // 2. 中心白色四角星芒
        if let (Some(white_brush), Ok(star_geom)) = (
            make_brush(rt, 0xFFFFFFFF),
            unsafe { factory.CreatePathGeometry() },
        ) {
            let s = r * 0.34;
            let c = r * 0.065;
            if let Ok(sink) = unsafe { star_geom.Open() } {
                unsafe {
                    sink.BeginFigure(Vector2 { X: cx, Y: cy - s }, D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                        point1: Vector2 { X: cx + c, Y: cy - c },
                        point2: Vector2 { X: cx + s, Y: cy },
                    });
                    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                        point1: Vector2 { X: cx + c, Y: cy + c },
                        point2: Vector2 { X: cx, Y: cy + s },
                    });
                    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                        point1: Vector2 { X: cx - c, Y: cy + c },
                        point2: Vector2 { X: cx - s, Y: cy },
                    });
                    sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                        point1: Vector2 { X: cx - c, Y: cy - c },
                        point2: Vector2 { X: cx, Y: cy - s },
                    });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = sink.Close();
                    rt.FillGeometry(&star_geom, &white_brush, None);
                }
            }
        }

        // 3. 圆头描边样式 + 左右双层对称声波弧（内白外浅蓝）
        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            ..Default::default()
        };
        let stroke_style: Option<ID2D1StrokeStyle> =
            unsafe { factory.CreateStrokeStyle(&stroke_props, None).ok() };
        let stroke_w = (r * 0.13).max(1.2);

        let draw_arc_pair = |arc_r: f32, half_angle_deg: f32, argb: u32| {
            let Some(brush) = make_brush(rt, argb) else {
                return;
            };
            let rad = half_angle_deg.to_radians();
            let dx = arc_r * rad.cos();
            let dy = arc_r * rad.sin();
            let arc_size = D2D_SIZE_F {
                width: arc_r,
                height: arc_r,
            };

            // 右侧弧：从右上顺时针到右下
            if let Ok(geom) = unsafe { factory.CreatePathGeometry() } {
                if let Ok(sink) = unsafe { geom.Open() } {
                    unsafe {
                        sink.BeginFigure(
                            Vector2 {
                                X: cx + dx,
                                Y: cy - dy,
                            },
                            D2D1_FIGURE_BEGIN_HOLLOW,
                        );
                        sink.AddArc(&D2D1_ARC_SEGMENT {
                            point: Vector2 {
                                X: cx + dx,
                                Y: cy + dy,
                            },
                            size: arc_size,
                            rotationAngle: 0.0,
                            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                            arcSize: D2D1_ARC_SIZE_SMALL,
                        });
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        rt.DrawGeometry(&geom, &brush, stroke_w, stroke_style.as_ref());
                    }
                }
            }

            // 左侧弧：从左下顺时针到左上
            if let Ok(geom) = unsafe { factory.CreatePathGeometry() } {
                if let Ok(sink) = unsafe { geom.Open() } {
                    unsafe {
                        sink.BeginFigure(
                            Vector2 {
                                X: cx - dx,
                                Y: cy + dy,
                            },
                            D2D1_FIGURE_BEGIN_HOLLOW,
                        );
                        sink.AddArc(&D2D1_ARC_SEGMENT {
                            point: Vector2 {
                                X: cx - dx,
                                Y: cy - dy,
                            },
                            size: arc_size,
                            rotationAngle: 0.0,
                            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                            arcSize: D2D1_ARC_SIZE_SMALL,
                        });
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        rt.DrawGeometry(&geom, &brush, stroke_w, stroke_style.as_ref());
                    }
                }
            }
        };

        draw_arc_pair(r * 0.50, 38.0, 0xFFFFFFFF);
        draw_arc_pair(r * 0.72, 45.0, 0xFF7DD3FC);
    }

    /// 绘制 5 层渐进柔阴影 + 圆角卡片底色 + 1 DIP 描边。
    pub fn draw_card_with_shadow(
        rt: &ID2D1DCRenderTarget,
        card_rect: D2D_RECT_F,
        radius: f32,
        theme: &ThemeTokens,
    ) {
        let layers: [(f32, f32, f32); 5] = if theme.is_dark {
            [
                (8.0, 3.0, 0.05),
                (6.0, 2.5, 0.08),
                (4.0, 2.0, 0.11),
                (2.2, 1.5, 0.14),
                (1.0, 0.8, 0.16),
            ]
        } else {
            [
                (8.0, 3.0, 0.015),
                (6.0, 2.5, 0.025),
                (4.0, 2.0, 0.035),
                (2.2, 1.5, 0.045),
                (1.0, 0.8, 0.055),
            ]
        };
        let (sr, sg, sb) = if theme.is_dark {
            (0.0f32, 0.0f32, 0.0f32)
        } else {
            (15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0)
        };
        unsafe {
            for (spread, y_off, a) in layers {
                let c = D2D1_COLOR_F {
                    r: sr,
                    g: sg,
                    b: sb,
                    a,
                };
                if let Ok(b) = rt.CreateSolidColorBrush(&c, None) {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: card_rect.left - spread,
                            top: card_rect.top - spread + y_off,
                            right: card_rect.right + spread,
                            bottom: card_rect.bottom + spread + y_off,
                        },
                        radiusX: radius + spread * 0.5,
                        radiusY: radius + spread * 0.5,
                    };
                    rt.FillRoundedRectangle(&rr, &b);
                }
            }
            if let Some(bg_brush) = make_brush(rt, theme.card_surface_argb()) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: card_rect,
                    radiusX: radius,
                    radiusY: radius,
                };
                rt.FillRoundedRectangle(&rr, &bg_brush);
            }
            if let Some(bd_brush) = make_brush(rt, theme.border_argb) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: card_rect.left + 0.5,
                        top: card_rect.top + 0.5,
                        right: card_rect.right - 0.5,
                        bottom: card_rect.bottom - 0.5,
                    },
                    radiusX: radius,
                    radiusY: radius,
                };
                rt.DrawRoundedRectangle(&rr, &bd_brush, 1.0, None);
            }
        }
    }

    pub fn create_text_format(
        dwrite: &IDWriteFactory,
        size_dip: f32,
        weight: DWRITE_FONT_WEIGHT,
    ) -> Option<IDWriteTextFormat> {
        unsafe {
            dwrite
                .CreateTextFormat(
                    w!("Microsoft YaHei UI"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size_dip,
                    w!("zh-CN"),
                )
                .ok()
        }
    }

    pub fn measure_text(
        dwrite: &IDWriteFactory,
        fmt: &IDWriteTextFormat,
        text: &str,
    ) -> Option<(f32, f32, IDWriteTextLayout)> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let layout = dwrite.CreateTextLayout(&wide, fmt, 4096.0, 256.0).ok()?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics).ok()?;
            Some((
                metrics.widthIncludingTrailingWhitespace.max(0.0),
                metrics.height.max(1.0),
                layout,
            ))
        }
    }

    pub fn measure_text_wrapped(
        dwrite: &IDWriteFactory,
        fmt: &IDWriteTextFormat,
        text: &str,
        max_w: f32,
        max_h: f32,
    ) -> Option<(f32, f32, IDWriteTextLayout)> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let layout = dwrite
                .CreateTextLayout(&wide, fmt, max_w.max(16.0), max_h.max(16.0))
                .ok()?;
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics).ok()?;
            Some((
                metrics.widthIncludingTrailingWhitespace.min(max_w).max(0.0),
                metrics.height.min(max_h).max(1.0),
                layout,
            ))
        }
    }

    pub fn measure_text_ellipsis(
        dwrite: &IDWriteFactory,
        fmt: &IDWriteTextFormat,
        text: &str,
        max_w: f32,
    ) -> Option<(f32, f32, IDWriteTextLayout)> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let layout = dwrite
                .CreateTextLayout(&wide, fmt, max_w.max(16.0), 48.0)
                .ok()?;
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if let Ok(sign) = dwrite.CreateEllipsisTrimmingSign(fmt) {
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = layout.SetTrimming(&trim, Some(&sign));
            }
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics).ok()?;
            Some((
                metrics.widthIncludingTrailingWhitespace.min(max_w).max(0.0),
                metrics.height.max(1.0),
                layout,
            ))
        }
    }

    pub fn draw_layout(
        rt: &ID2D1DCRenderTarget,
        x: f32,
        y: f32,
        layout: &IDWriteTextLayout,
        argb: u32,
    ) {
        if let Some(brush) = make_brush(rt, argb) {
            unsafe {
                rt.DrawTextLayout(
                    Vector2 { X: x, Y: y },
                    layout,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }
        }
    }

    pub fn is_system_dark_mode() -> bool {
        unsafe {
            let mut hkey = HKEY::default();
            let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut hkey).is_err() {
                return false;
            }
            let mut val: u32 = 1;
            let mut size = std::mem::size_of::<u32>() as u32;
            let ok = RegQueryValueExW(
                hkey,
                w!("AppsUseLightTheme"),
                None,
                None,
                Some(&mut val as *mut u32 as *mut u8),
                Some(&mut size),
            )
            .is_ok();
            let _ = RegCloseKey(hkey);
            ok && val == 0
        }
    }

    pub fn monitor_dpi_and_work_area(x: i32, y: i32) -> (f32, WorkRect) {
        unsafe {
            let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut dpi_x: u32 = 96;
            let mut dpi_y: u32 = 96;
            let dpi = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
                && dpi_x >= 96
            {
                dpi_x as f32
            } else {
                96.0
            };
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let work = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                WorkRect {
                    left: mi.rcWork.left,
                    top: mi.rcWork.top,
                    right: mi.rcWork.right,
                    bottom: mi.rcWork.bottom,
                }
            } else {
                WorkRect {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                }
            };
            (dpi, work)
        }
    }

    /// 当 TSF 尚未上报光标坐标（例如非组合态按 Shift 切换中/英）时，尝试回退获取系统光标或鼠标位置。
    pub fn detect_fallback_caret() -> Option<CaretRect> {
        unsafe {
            let mut gti = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if GetGUIThreadInfo(0, &mut gti).is_ok()
                && !gti.hwndCaret.is_invalid()
                && (gti.rcCaret.right > gti.rcCaret.left || gti.rcCaret.bottom > gti.rcCaret.top)
            {
                let mut tl = POINT {
                    x: gti.rcCaret.left,
                    y: gti.rcCaret.top,
                };
                let mut br = POINT {
                    x: gti.rcCaret.right,
                    y: gti.rcCaret.bottom,
                };
                if ClientToScreen(gti.hwndCaret, &mut tl).as_bool()
                    && ClientToScreen(gti.hwndCaret, &mut br).as_bool()
                {
                    return Some(CaretRect {
                        left: tl.x,
                        top: tl.y,
                        right: br.x,
                        bottom: br.y,
                    });
                }
            }
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                return Some(CaretRect {
                    left: pt.x,
                    top: pt.y,
                    right: pt.x + 2,
                    bottom: pt.y + 20,
                });
            }
        }
        None
    }

    pub fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn pcwstr(buf: &[u16]) -> PCWSTR {
        PCWSTR(buf.as_ptr())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_popup_handles_normal_overflow_and_left_monitor() {
        let work = WorkRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        // 正常落在光标下方
        let (x, y) = place_popup_near_caret(400, 300, 322, 320, 74, 12, work, 6);
        assert_eq!((x, y), (388, 316));

        // 右下越界：向左贴齐并翻转到光标上方
        let (x2, y2) = place_popup_near_caret(1850, 990, 1012, 320, 74, 12, work, 6);
        assert_eq!(x2, 1920 - 8 - 320 - 12);
        assert_eq!(y2, 990 - 74 - 6 - 12);

        // 左侧副屏负坐标
        let left_mon = WorkRect {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let (x3, y3) = place_popup_near_caret(-100, 200, 222, 300, 74, 12, left_mon, 6);
        assert_eq!(x3, -8 - 300 - 12);
        assert_eq!(y3, 222 + 6 - 12);
    }

    #[test]
    fn utf8_to_utf16_offset_is_safe_on_multibyte_and_oob() {
        let s = "ni好👋a";
        assert_eq!(utf8_byte_offset_to_utf16(s, 0), 0);
        assert_eq!(utf8_byte_offset_to_utf16(s, 2), 2);
        // '好' 占 3 字节 (2..5)，传 3 向下对齐到 2
        assert_eq!(utf8_byte_offset_to_utf16(s, 3), 2);
        assert_eq!(utf8_byte_offset_to_utf16(s, 5), 3);
        // '👋' 占 4 字节 (5..9)，UTF-16 占 2 个码元
        assert_eq!(utf8_byte_offset_to_utf16(s, 9), 5);
        assert_eq!(utf8_byte_offset_to_utf16(s, 999), 6);
    }

    #[test]
    fn pcm16_rms_level_scales_silence_and_voice() {
        assert_eq!(compute_pcm16_rms_level(&[]), 0);
        let silence = vec![0u8; 320];
        assert_eq!(compute_pcm16_rms_level(&silence), 0);
        let mut loud = Vec::with_capacity(320);
        for _ in 0..160 {
            loud.extend_from_slice(&12000i16.to_le_bytes());
        }
        let lv = compute_pcm16_rms_level(&loud);
        assert!(lv > 500 && lv <= 1000);
    }
}
