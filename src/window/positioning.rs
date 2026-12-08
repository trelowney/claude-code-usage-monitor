use super::*;

pub(super) fn position_at_taskbar() {
    let should_skip = {
        let state = lock_state();
        state
            .as_ref()
            .is_some_and(|s| s.dragging || s.collision_popped)
    };
    if should_skip {
        return;
    }
    refresh_dpi();
    let custom_position = {
        let state = lock_state();
        state.as_ref().and_then(|s| {
            if s.custom_theme_enabled {
                effective_theme_from_state(s).map(|mut theme| {
                    let runtime = theme_runtime_for_surface(&theme, 0, theme_runtime_from_state(s));
                    let (width, height) =
                        theme_engine::resolve_surface_size(&theme, 0, s.data.as_ref(), runtime);
                    theme.canvas.width = width;
                    theme.canvas.height = height;
                    let scale = theme_surface_scale(&theme, 0);
                    (s.hwnd.to_hwnd(), theme, scale)
                })
            } else {
                None
            }
        })
    };
    if let Some((hwnd, theme, scale)) = custom_position {
        position_custom_theme(hwnd, &theme, scale);
        return;
    }
    // Drop the app-state lock before any Win32 call that may synchronously
    // re-enter our window procedure.
    let (hwnd, embedded, tray_offset, taskbar_hwnd) = {
        let state = lock_state();
        let s = match state.as_ref() {
            Some(s) => s,
            None => return,
        };

        // Don't fight the user's drag
        if s.dragging {
            return;
        }

        let taskbar_hwnd = match s.taskbar_hwnd {
            Some(h) => h.to_hwnd(),
            None => {
                diagnose::log("position_at_taskbar skipped: no taskbar handle");
                return;
            }
        };

        (s.hwnd.to_hwnd(), s.embedded, s.tray_offset, taskbar_hwnd)
    };

    let taskbar_rect = match native_interop::get_taskbar_rect(taskbar_hwnd) {
        Some(r) => r,
        None => {
            diagnose::log("position_at_taskbar skipped: unable to query taskbar rect");
            return;
        }
    };

    let taskbar_height = taskbar_rect.bottom - taskbar_rect.top;
    let mut tray_left = taskbar_rect.right;
    let anchor_top = taskbar_rect.top;
    let anchor_height = taskbar_height;

    if let Some(tray_hwnd) = native_interop::find_child_window(taskbar_hwnd, "TrayNotifyWnd") {
        if let Some(tray_rect) = native_interop::get_window_rect_safe(tray_hwnd) {
            tray_left = tray_rect.left;
        }
    }

    let widget_width = total_widget_width();
    let max_offset = (tray_left - taskbar_rect.left - widget_width).max(0);
    let tray_offset = tray_offset.clamp(0, max_offset);
    let offset_changed = {
        let mut state = lock_state();
        if let Some(s) = state.as_mut() {
            if s.tray_offset != tray_offset {
                s.tray_offset = tray_offset;
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if offset_changed {
        save_state_settings();
    }

    let widget_height = total_widget_height();
    let y = compute_anchor_y(anchor_top, anchor_height, widget_height);
    // The widget is anchored to the taskbar's LEFT edge (not the system tray on
    // the right) so it doesn't sit on top of pinned/running app icons. `tray_left`
    // above is still used for `max_offset`, clamping the widget so a drag can't
    // push it into the system tray.
    if embedded {
        // Child window: coordinates relative to parent (taskbar)
        let x = tray_offset;
        native_interop::move_window(hwnd, x, y - taskbar_rect.top, widget_width, widget_height);
        diagnose::log(format!(
            "positioned embedded widget at x={x} y={} w={widget_width} h={widget_height}",
            y - taskbar_rect.top
        ));
    } else {
        // Topmost popup: screen coordinates
        let x = taskbar_rect.left + tray_offset;
        native_interop::move_window(hwnd, x, y, widget_width, widget_height);
        diagnose::log(format!(
            "positioned fallback widget at x={x} y={y} w={widget_width} h={widget_height}"
        ));
    }
}

pub(super) fn ensure_layered_window(hwnd: HWND) {
    unsafe {
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        if ex_style & WS_EX_LAYERED.0 as i32 == 0 {
            let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style | WS_EX_LAYERED.0 as i32);
        }
    }
}

pub(super) fn render_desktop_custom_window(hwnd: HWND, rendered: &theme_engine::RenderedTheme) {
    if let Err(error) = crate::desktop_compositor::present(hwnd, rendered) {
        diagnose::log(format!(
            "desktop theme render failed hwnd={:?} size={}x{} error={error}",
            hwnd, rendered.width, rendered.height
        ));
    }
}

pub(super) fn render_custom_window(
    hwnd: HWND,
    rendered: &theme_engine::RenderedTheme,
    desktop_nested: bool,
) {
    if desktop_nested {
        render_desktop_custom_window(hwnd, rendered);
        return;
    }

    let width = rendered.width as i32;
    let height = rendered.height as i32;
    // SAFETY: the DCs and bitmap are created here and released on every path; `info`
    // and the POINT/SIZE/BLENDFUNCTION are live locals. The pixel slice covers
    // `width * height` u32s, the size of the 32bpp DIB CreateDIBSection allocated at
    // `bits` (checked non-null), and is last used before the bitmap is deleted.
    unsafe {
        // Keep the DWM surface alive across frames. Desktop rendering uses a
        // separate DirectComposition window, so no layered-style reset is
        // needed here; reparenting resets it once in embed_as_child instead.
        ensure_layered_window(hwnd);
        // UpdateLayeredWindow expects a screen-compatible destination DC. A
        // window DC happened to work for taskbar-hosted children, but desktop
        // WorkerW/DefView composition can discard the resulting surface.
        let screen_dc = GetDC(None);
        let memory_dc = CreateCompatibleDC(Some(screen_dc));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(memory_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            .unwrap_or_default();
        if bitmap.is_invalid() || bits.is_null() {
            let _ = DeleteDC(memory_dc);
            ReleaseDC(None, screen_dc);
            return;
        }
        let old = SelectObject(memory_dc, bitmap.into());
        let window_pixels = std::slice::from_raw_parts_mut(
            bits as *mut u32,
            rendered.width as usize * rendered.height as usize,
        );
        for (target, source) in window_pixels.iter_mut().zip(&rendered.pixels) {
            // Windows normally lets mouse input pass through zero-alpha pixels in
            // layered windows. A nearly transparent pixel keeps the full surface
            // interactive without changing the theme renderer's pixel output.
            *target = if source >> 24 == 0 {
                0x0100_0000
            } else {
                *source
            };
        }
        let source = POINT { x: 0, y: 0 };
        let size = SIZE {
            cx: width,
            cy: height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        if let Err(error) = UpdateLayeredWindow(
            hwnd,
            Some(screen_dc),
            None,
            Some(&size),
            Some(memory_dc),
            Some(&source),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        ) {
            diagnose::log(format!(
                "custom theme render failed hwnd={:?} size={}x{} error={error}",
                hwnd, width, height
            ));
        }
        SelectObject(memory_dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory_dc);
        ReleaseDC(None, screen_dc);
    }
}

/// True when a hosted child is already the top sibling at exactly this
/// rectangle (origin in `parent` client coordinates).
pub(super) unsafe fn hosted_child_is_placed(
    hwnd: HWND,
    parent: HWND,
    origin: POINT,
    width: i32,
    height: i32,
) -> bool {
    if GetTopWindow(Some(parent)).ok() != Some(hwnd) {
        return false;
    }
    let Some(rect) = native_interop::get_window_rect_safe(hwnd) else {
        return false;
    };
    let mut current = [POINT {
        x: rect.left,
        y: rect.top,
    }];
    MapWindowPoints(None, Some(parent), &mut current);
    current[0].x == origin.x
        && current[0].y == origin.y
        && rect.right - rect.left == width
        && rect.bottom - rect.top == height
}

pub(super) fn position_custom_theme(hwnd: HWND, theme: &ThemeDocument, scale: f64) -> bool {
    position_custom_theme_internal(hwnd, theme, scale)
}

pub(super) fn position_custom_theme_internal(
    hwnd: HWND,
    theme: &ThemeDocument,
    scale: f64,
) -> bool {
    // Fork: a widget popped above the taskbar by a collision keeps the popup
    // position the collision handler gave it until it re-docks. Dragging is
    // not skipped here: this fork's drag moves the widget by rewriting the
    // theme's offset and re-rendering, so positioning must follow it live.
    let collision_popped = {
        let state = lock_state();
        state
            .as_ref()
            .is_some_and(|s| s.collision_popped && s.hwnd.to_hwnd() == hwnd)
    };
    if collision_popped {
        return true;
    }
    let taskbars = native_interop::find_taskbars();
    let displays = native_interop::find_monitors();
    let display_index = theme.placement.reference.display;
    let is_primary_surface = lock_state().as_ref().is_some_and(|state| {
        state.hwnd.to_hwnd() == hwnd
            || state
                .desktop_hwnds
                .first()
                .and_then(|window| *window)
                .map(SendHwnd::to_hwnd)
                == Some(hwnd)
    });
    if !is_primary_surface && display_index >= displays.len() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        return false;
    }
    let selected_display = displays
        .get(display_index)
        .copied()
        .or_else(|| displays.first().copied());
    let Some(display) = selected_display else {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        return false;
    };
    let taskbar = native_interop::taskbar_for_monitor(&taskbars, &displays, display.handle);
    let width = scaled_theme_dimension(theme.canvas.width.max(1), scale);
    let height = scaled_theme_dimension(theme.canvas.height.max(1), scale);
    let tray = taskbar
        .and_then(|tb| native_interop::find_child_window(tb.hwnd, "TrayNotifyWnd"))
        .and_then(native_interop::get_window_rect_safe);
    let rect = surface_screen_rect(
        &theme.placement,
        width,
        height,
        scale,
        display.rect,
        taskbar.map(|tb| tb.rect),
        tray,
    );
    let (x, y) = (rect.left, rect.top);
    let nest = theme
        .placement
        .nest
        .resolve(theme.placement.reference.region);
    unsafe {
        match nest {
            SurfaceNest::Taskbar => {
                let Some(taskbar) = taskbar else {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    return false;
                };
                native_interop::embed_as_child(hwnd, taskbar.hwnd);
                record_primary_taskbar(hwnd, taskbar.hwnd);
                let mut point = [POINT { x, y }];
                MapWindowPoints(None, Some(taskbar.hwnd), &mut point);
                // Routine renders land on the same rectangle; only touch the
                // window when its place or z-order actually has to change.
                if !hosted_child_is_placed(hwnd, taskbar.hwnd, point[0], width, height) {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOP),
                        point[0].x,
                        point[0].y,
                        width,
                        height,
                        SWP_NOACTIVATE,
                    );
                }
            }
            SurfaceNest::Desktop => {
                if let Some(desktop) = native_interop::find_desktop_host() {
                    if GetParent(hwnd).ok() != Some(desktop.parent) {
                        native_interop::embed_as_child(hwnd, desktop.parent);
                    }
                    let mut point = [POINT { x, y }];
                    MapWindowPoints(None, Some(desktop.parent), &mut point);
                    let _ = SetWindowPos(
                        hwnd,
                        Some(desktop.insert_after),
                        point[0].x,
                        point[0].y,
                        width,
                        height,
                        SWP_NOACTIVATE,
                    );
                } else {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    return false;
                }
            }
            SurfaceNest::TrayIcon => {
                let _ = ShowWindow(hwnd, SW_HIDE);
                return false;
            }
            SurfaceNest::Floating | SurfaceNest::Auto => {
                native_interop::make_popup(hwnd, true);
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE,
                );
            }
        }
    }
    true
}

/// Fork: remember which taskbar the primary surface is docked in. The
/// collision watchdog (`taskbar_collision_action`) and the pop-up/re-dock
/// handler read it; upstream recorded it as a side effect of its tray-icon
/// event hook, which this fork does not use. Mirrors never replace it.
fn record_primary_taskbar(surface: HWND, taskbar: HWND) {
    if let Some(state) = lock_state().as_mut() {
        if state.hwnd.to_hwnd() == surface {
            state.taskbar_hwnd = Some(SendHwnd::from_hwnd(taskbar));
            state.embedded = true;
        }
    }
}

pub(super) fn sync_theme_window_visibility() {
    let (theme, data, runtime, windows) = {
        let state = lock_state();
        let Some(state) = state.as_ref() else {
            return;
        };
        if !state.custom_theme_enabled {
            return;
        }
        let Some(theme) = effective_theme_from_state(state) else {
            return;
        };
        (
            theme,
            state.data.clone(),
            theme_runtime_from_state(state),
            std::iter::once(state.hwnd)
                .chain(state.mirror_hwnds.iter().copied())
                .collect::<Vec<_>>(),
        )
    };
    let display_count = native_interop::find_monitors().len();
    unsafe {
        for (surface_index, surface) in theme.surfaces.iter().enumerate() {
            let nest = surface
                .placement
                .nest
                .resolve(surface.placement.reference.region);
            if nest != SurfaceNest::Floating {
                continue;
            }
            let Some(regular_window) = windows.get(surface_index) else {
                continue;
            };
            let hwnd = regular_window.to_hwnd();
            if !IsWindow(Some(hwnd)).as_bool() {
                continue;
            }
            let surface_runtime = theme_runtime_for_surface(&theme, surface_index, runtime);
            let has_display =
                surface_index == 0 || surface.placement.reference.display < display_count;
            let should_show = has_display
                && theme_engine::surface_should_render(
                    &theme,
                    surface_index,
                    data.as_ref(),
                    surface_runtime,
                )
                && !foreground_is_fullscreen_on_display(surface.placement.reference.display);
            if should_show == IsWindowVisible(hwnd).as_bool() {
                continue;
            }
            if should_show {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            let _ = ShowWindow(
                hwnd,
                if should_show {
                    SW_SHOWNOACTIVATE
                } else {
                    SW_HIDE
                },
            );
        }
    }
}

pub(super) fn foreground_is_fullscreen_on_display(display_index: usize) -> bool {
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.is_invalid()
            || !IsWindowVisible(foreground).as_bool()
            || IsIconic(foreground).as_bool()
        {
            return false;
        }
        let class = native_interop::window_class_name(foreground).unwrap_or_default();
        if matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return false;
        }
        let is_ours = {
            let state = lock_state();
            state.as_ref().is_some_and(|state| {
                state.hwnd.to_hwnd() == foreground
                    || state
                        .mirror_hwnds
                        .iter()
                        .any(|window| window.to_hwnd() == foreground)
                    || state
                        .desktop_hwnds
                        .iter()
                        .flatten()
                        .any(|window| window.to_hwnd() == foreground)
            })
        };
        if is_ours {
            return false;
        }

        let displays = native_interop::find_monitors();
        let Some(display) = displays
            .get(display_index)
            .copied()
            .or_else(|| displays.first().copied())
        else {
            return false;
        };
        if MonitorFromWindow(foreground, MONITOR_DEFAULTTONULL) != display.handle {
            return false;
        }
        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            foreground,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut _ as *mut std::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_err()
            && GetWindowRect(foreground, &mut rect).is_err()
        {
            return false;
        }
        rect_covers_monitor(rect, display.rect)
    }
}

pub(super) fn rect_covers_monitor(rect: RECT, monitor: RECT) -> bool {
    const EDGE_TOLERANCE: i32 = 2;
    rect.left <= monitor.left + EDGE_TOLERANCE
        && rect.top <= monitor.top + EDGE_TOLERANCE
        && rect.right >= monitor.right - EDGE_TOLERANCE
        && rect.bottom >= monitor.bottom - EDGE_TOLERANCE
}

pub(super) fn aligned_origin(
    reference_start: i32,
    reference_length: i32,
    surface_length: i32,
    reference_factor: f64,
    surface_factor: f64,
    offset: i32,
) -> i32 {
    (reference_start as f64 + reference_length as f64 * reference_factor
        - surface_length as f64 * surface_factor)
        .round() as i32
        + offset
}

pub(super) fn horizontal_anchor_factor(anchor: HorizontalAnchor) -> f64 {
    match anchor {
        HorizontalAnchor::Left => 0.0,
        HorizontalAnchor::Center => 0.5,
        HorizontalAnchor::Right => 1.0,
    }
}

pub(super) fn vertical_anchor_factor(anchor: VerticalAnchor) -> f64 {
    match anchor {
        VerticalAnchor::Top => 0.0,
        VerticalAnchor::Center => 0.5,
        VerticalAnchor::Bottom => 1.0,
    }
}

pub(super) fn compute_anchor_y(anchor_top: i32, anchor_height: i32, widget_height: i32) -> i32 {
    let anchor_bottom = anchor_top + anchor_height;
    (anchor_bottom - widget_height).max(anchor_top)
}

pub(super) struct WidgetFrame {
    pub width: i32,
    pub height: i32,
}

pub(super) fn widget_frame(
    theme: &ThemeDocument,
    data: Option<&AppUsageData>,
    runtime: ThemeRuntime,
    scale: f64,
) -> WidgetFrame {
    let (width, height) = theme_engine::resolve_surface_size(theme, 0, data, runtime);
    WidgetFrame {
        width: scaled_theme_dimension(width, scale),
        height: scaled_theme_dimension(height, scale),
    }
}

pub(super) fn system_tray_reference(taskbar: RECT, tray: Option<RECT>) -> RECT {
    tray.unwrap_or_else(|| {
        if native_interop::is_taskbar_horizontal(taskbar) {
            RECT {
                left: taskbar.right,
                ..taskbar
            }
        } else {
            RECT {
                top: taskbar.bottom,
                ..taskbar
            }
        }
    })
}

pub(super) fn surface_screen_rect(
    placement: &theme_engine::Placement,
    width: i32,
    height: i32,
    scale: f64,
    monitor: RECT,
    taskbar: Option<RECT>,
    tray: Option<RECT>,
) -> RECT {
    let reference = match placement.reference.region {
        ReferenceRegion::Monitor => monitor,
        ReferenceRegion::Taskbar => taskbar.unwrap_or(monitor),
        ReferenceRegion::SystemTray => taskbar
            .map(|tb| system_tray_reference(tb, tray))
            .unwrap_or(monitor),
    };
    let x = aligned_origin(
        reference.left,
        reference.right - reference.left,
        width,
        horizontal_anchor_factor(placement.horizontal),
        horizontal_anchor_factor(placement.surface_horizontal.unwrap_or(placement.horizontal)),
        (placement.offset_x as f64 * scale).round() as i32,
    );
    let y = aligned_origin(
        reference.top,
        reference.bottom - reference.top,
        height,
        vertical_anchor_factor(placement.vertical),
        vertical_anchor_factor(placement.surface_vertical.unwrap_or(placement.vertical)),
        (placement.offset_y as f64 * scale).round() as i32,
    );
    RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    }
}
