//! Opening the overlay on the screen the user is working on.
//!
//! The placement math lives in `synapt_core::placement`; this module is the glue
//! to Tauri. [`position_before_show`] is the single entry point: every path
//! that shows the main window (hotkey, tray, setup flow) calls it immediately
//! before `show()`, so the window is already on the right monitor when it
//! appears and never flashes on the wrong one.
//!
//! Coordinate spaces. The core functions need one consistent global space for
//! the cursor and every monitor. On Windows, tao reports true physical desktop
//! pixels for all of them and positions windows in physical pixels, so values
//! pass through unchanged. On macOS (and X11), tao derives each monitor's
//! "physical" rectangle by multiplying its logical rectangle by that monitor's
//! own scale factor, and the cursor by the primary monitor's scale, so raw
//! physical values from two monitors with different scales do not share a
//! space. There the boundary divides every value back to logical points, which
//! is the space the OS positions windows in, runs the same core math with a
//! scale factor of 1.0, and sets a logical position.

use std::sync::atomic::{AtomicU8, Ordering};

use synapt_core::placement::{self, LogicalSize, MonitorInfo, Point, Rect, ScreenMode};

/// Settings key that chooses the screen the overlay opens on.
pub const WINDOW_SCREEN_KEY: &str = "window_screen";

/// The cached mode, so the show path never waits on the database.
static SCREEN_MODE: AtomicU8 = AtomicU8::new(0);

/// Parse a stored `window_screen` value. Anything but "primary" means cursor.
pub fn parse_screen_mode(value: Option<&str>) -> ScreenMode {
    match value.map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("primary") => ScreenMode::Primary,
        _ => ScreenMode::Cursor,
    }
}

/// Whether a value is one the `window_screen` setting accepts.
pub fn is_valid_screen_value(value: &str) -> bool {
    matches!(value, "cursor" | "primary")
}

/// Remember the mode for later shows.
pub fn set_cached_mode(mode: ScreenMode) {
    let raw = match mode {
        ScreenMode::Cursor => 0,
        ScreenMode::Primary => 1,
    };
    SCREEN_MODE.store(raw, Ordering::Relaxed);
}

/// The mode currently in effect.
pub fn cached_mode() -> ScreenMode {
    match SCREEN_MODE.load(Ordering::Relaxed) {
        1 => ScreenMode::Primary,
        _ => ScreenMode::Cursor,
    }
}

/// Whether cursor-based placement works in this session.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PlacementSupport {
    /// True when the overlay can be moved to the cursor's screen.
    pub supported: bool,
    /// Why it cannot, when it cannot.
    pub reason: Option<String>,
}

/// Decide support from whether the session is Wayland. Native Wayland reports
/// a cursor of (0, 0) and ignores window positions; under XWayland the cursor
/// is only known while it is over an X11 window, so both are unsupported.
pub fn support_for(wayland_session: bool) -> PlacementSupport {
    if wayland_session {
        PlacementSupport {
            supported: false,
            reason: Some(
                "Wayland does not let apps read the cursor position or place their own windows. \
                 The compositor decides where the overlay opens."
                    .to_string(),
            ),
        }
    } else {
        PlacementSupport { supported: true, reason: None }
    }
}

/// Support in the current session.
pub fn current_support() -> PlacementSupport {
    support_for(crate::hotkey::uses_portal())
}

/// What the show path should do with the window position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementDecision {
    /// Move the window to the cursor's monitor.
    FollowCursor,
    /// Leave the window where it is (today's behaviour).
    Keep,
}

/// Choose between following the cursor and leaving the window alone.
pub fn decide(mode: ScreenMode, support: &PlacementSupport) -> PlacementDecision {
    if mode == ScreenMode::Cursor && support.supported {
        PlacementDecision::FollowCursor
    } else {
        PlacementDecision::Keep
    }
}

/// Bring one Tauri monitor into the shared global space (see module docs).
fn to_monitor_info(monitor: &tauri::Monitor, primary: Option<&tauri::Monitor>) -> MonitorInfo {
    let scale = monitor.scale_factor();
    let is_primary = primary.is_some_and(|p| {
        p.position() == monitor.position() && p.size() == monitor.size()
    });
    let work = monitor.work_area();
    let bounds = Rect {
        x: monitor.position().x,
        y: monitor.position().y,
        width: monitor.size().width,
        height: monitor.size().height,
    };
    let work_area = Rect {
        x: work.position.x,
        y: work.position.y,
        width: work.size.width,
        height: work.size.height,
    };
    if cfg!(target_os = "windows") {
        MonitorInfo { bounds, work_area, scale_factor: scale, is_primary }
    } else {
        MonitorInfo {
            bounds: rect_to_logical(bounds, scale),
            work_area: rect_to_logical(work_area, scale),
            scale_factor: 1.0,
            is_primary,
        }
    }
}

fn rect_to_logical(rect: Rect, scale: f64) -> Rect {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    Rect {
        x: (f64::from(rect.x) / scale).round() as i32,
        y: (f64::from(rect.y) / scale).round() as i32,
        width: (f64::from(rect.width) / scale).round() as u32,
        height: (f64::from(rect.height) / scale).round() as u32,
    }
}

/// Bring the cursor into the shared global space.
fn cursor_point(x: f64, y: f64, primary_scale: f64) -> Point {
    let scale = if cfg!(target_os = "windows") || !(primary_scale.is_finite() && primary_scale > 0.0) {
        1.0
    } else {
        primary_scale
    };
    Point { x: (x / scale).floor() as i32, y: (y / scale).floor() as i32 }
}

/// Move the main window onto the screen chosen by the `window_screen` setting,
/// centred in that screen's usable area. Call right before `show()`. Any lookup
/// failure leaves the window where it is and logs at debug level.
pub fn position_before_show(window: &tauri::WebviewWindow) {
    let support = current_support();
    if decide(cached_mode(), &support) == PlacementDecision::Keep {
        tracing::debug!(
            "placement: keeping the current position (mode {:?}, supported {})",
            cached_mode(),
            support.supported
        );
        return;
    }
    if let Err(reason) = place_on_cursor_monitor(window) {
        tracing::debug!("placement: keeping the current position: {reason}");
    }
}

fn place_on_cursor_monitor(window: &tauri::WebviewWindow) -> Result<(), String> {
    let monitors = window.available_monitors().map_err(|e| format!("monitors: {e}"))?;
    let primary = window.primary_monitor().map_err(|e| format!("primary monitor: {e}"))?;
    let cursor = window.cursor_position().map_err(|e| format!("cursor: {e}"))?;

    let infos: Vec<MonitorInfo> =
        monitors.iter().map(|m| to_monitor_info(m, primary.as_ref())).collect();
    let primary_scale = primary.as_ref().map(|p| p.scale_factor()).unwrap_or(1.0);
    let point = cursor_point(cursor.x, cursor.y, primary_scale);

    let window_scale = window.scale_factor().map_err(|e| format!("scale: {e}"))?;
    let outer = window.outer_size().map_err(|e| format!("size: {e}"))?;
    let logical = LogicalSize {
        width: f64::from(outer.width) / window_scale,
        height: f64::from(outer.height) / window_scale,
    };

    let (frame, _) = placement::place_window(&infos, Some(point), ScreenMode::Cursor, logical)
        .ok_or_else(|| "no monitors reported".to_string())?;

    #[cfg(target_os = "macos")]
    match crate::platform::macos::set_window_top_left_sync(
        window,
        f64::from(frame.x),
        f64::from(frame.y),
    ) {
        Ok(()) => return Ok(()),
        Err(e) => tracing::debug!("placement: synchronous move unavailable ({e}), queueing it"),
    }

    let result = if cfg!(target_os = "windows") {
        window.set_position(tauri::PhysicalPosition::new(frame.x, frame.y))
    } else {
        window.set_position(tauri::LogicalPosition::new(f64::from(frame.x), f64::from(frame.y)))
    };
    result.map_err(|e| format!("set position: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_setting_values() {
        assert_eq!(parse_screen_mode(None), ScreenMode::Cursor);
        assert_eq!(parse_screen_mode(Some("cursor")), ScreenMode::Cursor);
        assert_eq!(parse_screen_mode(Some("primary")), ScreenMode::Primary);
        assert_eq!(parse_screen_mode(Some(" Primary ")), ScreenMode::Primary);
        assert_eq!(parse_screen_mode(Some("garbage")), ScreenMode::Cursor);
        assert_eq!(parse_screen_mode(Some("")), ScreenMode::Cursor);
    }

    #[test]
    fn validates_setting_values() {
        assert!(is_valid_screen_value("cursor"));
        assert!(is_valid_screen_value("primary"));
        assert!(!is_valid_screen_value("Primary"));
        assert!(!is_valid_screen_value("left"));
    }

    #[test]
    fn cache_round_trips() {
        set_cached_mode(ScreenMode::Primary);
        assert_eq!(cached_mode(), ScreenMode::Primary);
        set_cached_mode(ScreenMode::Cursor);
        assert_eq!(cached_mode(), ScreenMode::Cursor);
    }

    #[test]
    fn wayland_is_unsupported_with_reason() {
        let wayland = support_for(true);
        assert!(!wayland.supported);
        assert!(wayland.reason.is_some());
        let other = support_for(false);
        assert!(other.supported);
        assert!(other.reason.is_none());
    }

    #[test]
    fn fallback_decisions() {
        let yes = support_for(false);
        let no = support_for(true);
        assert_eq!(decide(ScreenMode::Cursor, &yes), PlacementDecision::FollowCursor);
        assert_eq!(decide(ScreenMode::Primary, &yes), PlacementDecision::Keep);
        assert_eq!(decide(ScreenMode::Cursor, &no), PlacementDecision::Keep);
        assert_eq!(decide(ScreenMode::Primary, &no), PlacementDecision::Keep);
    }

    #[test]
    fn logical_conversion_divides_by_scale() {
        let r = rect_to_logical(Rect { x: 5120, y: -200, width: 3840, height: 2160 }, 2.0);
        assert_eq!(r, Rect { x: 2560, y: -100, width: 1920, height: 1080 });
        let same = rect_to_logical(Rect { x: 1, y: 2, width: 3, height: 4 }, 0.0);
        assert_eq!(same, Rect { x: 1, y: 2, width: 3, height: 4 });
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn cursor_uses_primary_scale_outside_windows() {
        assert_eq!(cursor_point(6000.0, 300.0, 2.0), Point { x: 3000, y: 150 });
        assert_eq!(cursor_point(-1.5, 10.0, f64::NAN), Point { x: -2, y: 10 });
    }
}
