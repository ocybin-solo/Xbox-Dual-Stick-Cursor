#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use enigo::{
    Axis as ScrollAxis, Button as MouseButton, Coordinate, Direction, Enigo, Mouse, Settings,
};
use gilrs::{Axis, Button, EventType, Gilrs};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State};

// ---------------------------------------------------------------------------------------
// Config (owned by the webview, mirrored here)
// ---------------------------------------------------------------------------------------

/// Actions that can be bound to a gamepad button from the menu.
const ACTIONS: [&str; 6] = [
    "leftClick",
    "rightClick",
    "middleClick",
    "scrollUp",
    "scrollDown",
    "switchMonitor",
];

fn default_bindings() -> HashMap<String, String> {
    let mut b = HashMap::new();
    for a in ACTIONS {
        b.insert(a.to_string(), String::new());
    }
    b.insert("leftClick".to_string(), "RightTrigger2".to_string());
    b.insert("rightClick".to_string(), "LeftTrigger2".to_string());
    b
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CursorConfig {
    pub primary_radius_pct: f32,
    pub secondary_radius_px: f32,
    pub deadzone: f32,
    pub smoothing: f32,
    pub swap_sticks: bool,
    pub show_rings: bool,
    pub show_tether: bool,
    pub debug: bool,
    pub cursor_shape: String,
    pub primary_color: String,
    pub secondary_color: String,
    pub menu_open: bool,
    pub bindings: HashMap<String, String>,
}

impl Default for CursorConfig {
    fn default() -> Self {
        Self {
            primary_radius_pct: 123.0,
            secondary_radius_px: 380.0,
            deadzone: 0.08,
            smoothing: 0.25,
            swap_sticks: false,
            show_rings: false,
            show_tether: false,
            debug: false,
            cursor_shape: "crosshair".to_string(),
            primary_color: "#22d3ee".to_string(),
            secondary_color: "#fbbf24".to_string(),
            menu_open: false,
            bindings: default_bindings(),
        }
    }
}

// ---------------------------------------------------------------------------------------
// Telemetry sent to the webview
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct DebugInfo {
    win_x: i32,
    win_y: i32,
    win_w: u32,
    win_h: u32,
    win_scale: f64,
    mon_x: i32,
    mon_y: i32,
    mon_w: u32,
    mon_h: u32,
    mon_scale: f64,
    cursor_x: Option<i32>,
    cursor_y: Option<i32>,
}

/// Positions here are PHYSICAL pixels with the origin at the top-left of the overlay window.
/// The page divides them by its own devicePixelRatio (see toCssPixels in index.html).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct OverlayTelemetry {
    primary_x: f32,
    primary_y: f32,
    secondary_x: f32,
    secondary_y: f32,
    primary_radius_px: f32,
    secondary_radius_px: f32,
    center_x: f32,
    center_y: f32,
    sticks_active: bool,
    monitor_index: usize,
    monitor_count: usize,
    gamepad_name: Option<String>,
    menu_open: bool,
    bindings: HashMap<String, String>,
    listening: Option<String>,
    bind_seq: u32,
    // D-pad / A / B presses while the menu is open ("up", "down", "left", "right", "accept", "back").
    // nav_seq increases on every press so the page can tell repeats apart.
    nav_seq: u32,
    nav_action: String,
    debug: Option<DebugInfo>,
}

type SharedTelemetry = Arc<Mutex<Option<OverlayTelemetry>>>;

#[derive(Clone)]
struct Shared {
    config: Arc<Mutex<CursorConfig>>,
    // Latest telemetry, so the webview can poll it if event listening is ever blocked.
    telemetry: SharedTelemetry,
    // Some(action) while the menu is waiting for the next gamepad button press
    listening: Arc<Mutex<Option<String>>>,
    switch_requested: Arc<AtomicBool>,
}

struct AppState {
    shared: Shared,
}

// ---------------------------------------------------------------------------------------
// Geometry: monitors and the overlay window, always in PHYSICAL desktop pixels
// ---------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct MonRect {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    scale: f64,
}

impl MonRect {
    const FALLBACK: MonRect = MonRect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
        scale: 1.0,
    };
}

#[derive(Clone, Copy, Debug)]
struct WinRect {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    scale: f64,
}

impl WinRect {
    const FALLBACK: WinRect = WinRect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
        scale: 1.0,
    };
}

/// All monitors, ordered left-to-right then top-to-bottom.
fn list_monitors(app: &AppHandle) -> Vec<MonRect> {
    let mut out = Vec::new();
    if let Some(win) = app.get_webview_window("overlay") {
        if let Ok(ms) = win.available_monitors() {
            for m in ms {
                let p = m.position();
                let s = m.size();
                out.push(MonRect {
                    x: p.x,
                    y: p.y,
                    w: s.width,
                    h: s.height,
                    scale: m.scale_factor(),
                });
            }
        }
    }
    out.sort_by_key(|m| (m.x, m.y));
    out
}

fn read_window(app: &AppHandle) -> Option<WinRect> {
    let win = app.get_webview_window("overlay")?;
    let p = win.outer_position().ok()?;
    let s = win.inner_size().ok()?;
    let scale = win.scale_factor().ok()?;
    if scale <= 0.0 {
        return None;
    }
    Some(WinRect {
        x: p.x,
        y: p.y,
        w: s.width,
        h: s.height,
        scale,
    })
}

/// Pin the overlay to exactly cover the given monitor (only touches the window if it is off).
fn place_overlay(app: &AppHandle, m: &MonRect) {
    if let Some(win) = app.get_webview_window("overlay") {
        if win.is_maximized().unwrap_or(false) {
            let _ = win.unmaximize();
        }
        let pos_ok = win
            .outer_position()
            .map(|p| (p.x - m.x).abs() <= 1 && (p.y - m.y).abs() <= 1)
            .unwrap_or(false);
        let size_ok = win
            .inner_size()
            .map(|s| {
                (s.width as i64 - m.w as i64).abs() <= 2 && (s.height as i64 - m.h as i64).abs() <= 2
            })
            .unwrap_or(false);
        if !(pos_ok && size_ok) {
            let _ = win.set_position(PhysicalPosition::new(m.x, m.y));
            let _ = win.set_size(PhysicalSize::new(m.w, m.h));
        }
    }
}

/// Click-through when the menu is closed; interactive when it is open.
fn apply_menu_state(app: &AppHandle, open: bool, take_focus: bool) {
    if let Some(window) = app.get_webview_window("overlay") {
        let _ = window.set_ignore_cursor_events(!open);
        if open && take_focus {
            let _ = window.set_focus();
        }
    }
}

// ---------------------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------------------

#[tauri::command]
fn update_config(
    app: AppHandle,
    state: State<AppState>,
    new_config: CursorConfig,
) -> Result<(), String> {
    let menu_open = new_config.menu_open;
    let was_open = {
        let mut cfg = state.shared.config.lock().map_err(|e| e.to_string())?;
        let prev = cfg.menu_open;
        *cfg = new_config;
        prev
    };
    apply_menu_state(&app, menu_open, menu_open && !was_open);
    Ok(())
}

#[tauri::command]
fn get_telemetry(state: State<AppState>) -> Option<OverlayTelemetry> {
    state.shared.telemetry.lock().ok().and_then(|t| t.clone())
}

/// Start listening for the next gamepad button press and bind it to `action`.
/// An empty action cancels listening.
#[tauri::command]
fn start_binding(state: State<AppState>, action: String) {
    if let Ok(mut l) = state.shared.listening.lock() {
        *l = if action.is_empty() { None } else { Some(action) };
    }
}

#[tauri::command]
fn switch_monitor(state: State<AppState>) {
    state.shared.switch_requested.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

// ---------------------------------------------------------------------------------------
// Gamepad loop
// ---------------------------------------------------------------------------------------

fn apply_radial_deadzone(x: f32, y: f32, deadzone: f32) -> (f32, f32) {
    let mag = (x * x + y * y).sqrt();
    if mag <= deadzone {
        return (0.0, 0.0);
    }
    let clamped = mag.min(1.0);
    let scaled = (clamped - deadzone) / (1.0 - deadzone).max(0.001);
    let nx = (x / mag) * scaled;
    let ny = (y / mag) * scaled;
    (nx, ny)
}

fn active_gamepad_name(gilrs: &Gilrs) -> Option<String> {
    gilrs
        .gamepads()
        .find(|(_, gp)| gp.is_connected())
        .map(|(_, gp)| gp.name().to_string())
}

/// Names of every action bound to the given gamepad button.
fn actions_for_button(shared: &Shared, button_name: &str) -> Vec<String> {
    let cfg = shared.config.lock().unwrap();
    cfg.bindings
        .iter()
        .filter(|(_, v)| v.as_str() == button_name)
        .map(|(k, _)| k.clone())
        .collect()
}

fn start_gamepad_loop(app: AppHandle, shared: Shared) {
    thread::spawn(move || {
        let mut gilrs = match Gilrs::new() {
            Ok(g) => g,
            Err(e) => {
                eprintln!("Failed to initialize gilrs gamepad backend: {e}");
                return;
            }
        };

        let mut enigo = Enigo::new(&Settings::default()).ok();

        let mut raw_lx: f32 = 0.0;
        let mut raw_ly: f32 = 0.0;
        let mut raw_rx: f32 = 0.0;
        let mut raw_ry: f32 = 0.0;

        // Start on the monitor the mouse cursor is currently on
        let mut mons = list_monitors(&app);
        let mut active: usize = 0;
        if let Some(ref e) = enigo {
            if let Ok((cx, cy)) = e.location() {
                if let Some(i) = mons.iter().position(|m| {
                    cx >= m.x && cx < m.x + m.w as i32 && cy >= m.y && cy < m.y + m.h as i32
                }) {
                    active = i;
                }
            }
        }
        let mut mon = mons.get(active).copied().unwrap_or(MonRect::FALLBACK);
        place_overlay(&app, &mon);
        let mut win = read_window(&app).unwrap_or(WinRect::FALLBACK);

        let mut gamepad_name = active_gamepad_name(&gilrs);
        let mut last_slow_tick = Instant::now();
        let mut last_topmost_tick = Instant::now();
        let mut last_tick = Instant::now();
        let mut last_scroll = Instant::now();
        let mut scroll_dir: i32 = 0;

        // Smoothed stick vectors: (primary x, primary y, secondary x, secondary y)
        let mut sm: (f32, f32, f32, f32) = (0.0, 0.0, 0.0, 0.0);
        let mut last_os: Option<(i32, i32)> = None;
        let mut bind_seq: u32 = 0;

        // Menu navigation state
        let mut nav_seq: u32 = 0;
        let mut nav_action = String::new();
        // buttons whose press was used for menu navigation (their release must not trigger actions)
        let mut nav_consumed: HashSet<String> = HashSet::new();
        // held D-pad direction for auto-repeat: (button name, action, pressed at, last repeat)
        let mut nav_held: Option<(String, &'static str, Instant, Instant)> = None;

        let mut last_telemetry: Option<OverlayTelemetry> = None;
        let mut last_emit = Instant::now();

        loop {
            // ---- gamepad events ----
            while let Some(ev) = gilrs.next_event() {
                match ev.event {
                    EventType::AxisChanged(axis, val, _) => match axis {
                        Axis::LeftStickX => raw_lx = val,
                        // gilrs Y axis is positive-up; invert to screen coordinates (positive-down)
                        Axis::LeftStickY => raw_ly = -val,
                        Axis::RightStickX => raw_rx = val,
                        Axis::RightStickY => raw_ry = -val,
                        _ => {}
                    },
                    EventType::ButtonPressed(btn, _) => {
                        let name = format!("{btn:?}");
                        #[cfg(debug_assertions)]
                        eprintln!("gamepad button pressed: {name}");

                        let is_menu_btn = matches!(btn, Button::Select | Button::Start);

                        // Waiting for the menu's "assign button" request?
                        let pending = shared.listening.lock().unwrap().clone();
                        if let Some(action) = pending {
                            // Any press ends listening; View/Menu only cancels it
                            if let Ok(mut l) = shared.listening.lock() {
                                *l = None;
                            }
                            if !is_menu_btn {
                                {
                                    let mut cfg = shared.config.lock().unwrap();
                                    // one button drives one action: free it from any other action
                                    for v in cfg.bindings.values_mut() {
                                        if *v == name {
                                            v.clear();
                                        }
                                    }
                                    cfg.bindings.insert(action, name);
                                }
                                bind_seq = bind_seq.wrapping_add(1);
                            }
                            continue;
                        }

                        // View / Back (gilrs: Select) or Start toggles the settings menu
                        if is_menu_btn {
                            let new_menu_state = {
                                let mut cfg = shared.config.lock().unwrap();
                                cfg.menu_open = !cfg.menu_open;
                                cfg.menu_open
                            };
                            apply_menu_state(&app, new_menu_state, new_menu_state);
                            continue;
                        }

                        // While the menu is open, D-pad / A / B navigate it instead of
                        // triggering any bound action
                        let menu_is_open = shared.config.lock().unwrap().menu_open;
                        if menu_is_open {
                            let nav = match btn {
                                Button::DPadUp => Some("up"),
                                Button::DPadDown => Some("down"),
                                Button::DPadLeft => Some("left"),
                                Button::DPadRight => Some("right"),
                                Button::South => Some("accept"),
                                Button::East => Some("back"),
                                _ => None,
                            };
                            if let Some(a) = nav {
                                nav_seq = nav_seq.wrapping_add(1);
                                nav_action = a.to_string();
                                nav_consumed.insert(name.clone());
                                if matches!(a, "up" | "down" | "left" | "right") {
                                    nav_held = Some((name.clone(), a, Instant::now(), Instant::now()));
                                }
                                continue;
                            }
                        }

                        for action in actions_for_button(&shared, &name) {
                            match action.as_str() {
                                "leftClick" => {
                                    if let Some(ref mut m) = enigo {
                                        let _ = m.button(MouseButton::Left, Direction::Press);
                                    }
                                }
                                "rightClick" => {
                                    if let Some(ref mut m) = enigo {
                                        let _ = m.button(MouseButton::Right, Direction::Press);
                                    }
                                }
                                "middleClick" => {
                                    if let Some(ref mut m) = enigo {
                                        let _ = m.button(MouseButton::Middle, Direction::Press);
                                    }
                                }
                                "scrollUp" => scroll_dir = -1,
                                "scrollDown" => scroll_dir = 1,
                                "switchMonitor" => {
                                    shared.switch_requested.store(true, Ordering::SeqCst)
                                }
                                _ => {}
                            }
                        }
                    }
                    EventType::ButtonReleased(btn, _) => {
                        let name = format!("{btn:?}");
                        if nav_consumed.remove(&name) {
                            if nav_held.as_ref().map(|h| h.0 == name).unwrap_or(false) {
                                nav_held = None;
                            }
                            continue;
                        }
                        for action in actions_for_button(&shared, &name) {
                            match action.as_str() {
                                "leftClick" => {
                                    if let Some(ref mut m) = enigo {
                                        let _ = m.button(MouseButton::Left, Direction::Release);
                                    }
                                }
                                "rightClick" => {
                                    if let Some(ref mut m) = enigo {
                                        let _ = m.button(MouseButton::Right, Direction::Release);
                                    }
                                }
                                "middleClick" => {
                                    if let Some(ref mut m) = enigo {
                                        let _ = m.button(MouseButton::Middle, Direction::Release);
                                    }
                                }
                                "scrollUp" => {
                                    if scroll_dir == -1 {
                                        scroll_dir = 0;
                                    }
                                }
                                "scrollDown" => {
                                    if scroll_dir == 1 {
                                        scroll_dir = 0;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }

            // ---- switch monitor (button binding or menu button) ----
            if shared.switch_requested.swap(false, Ordering::SeqCst) {
                mons = list_monitors(&app);
                if !mons.is_empty() {
                    active = (active + 1) % mons.len();
                    mon = mons[active];
                    place_overlay(&app, &mon);
                    if let Some(w) = read_window(&app) {
                        win = w;
                    }
                    // park the real cursor in the middle of the new monitor
                    if let Some(ref mut m) = enigo {
                        let _ = m.move_mouse(
                            mon.x + (mon.w as i32) / 2,
                            mon.y + (mon.h as i32) / 2,
                            Coordinate::Abs,
                        );
                    }
                    sm = (0.0, 0.0, 0.0, 0.0);
                    last_os = None;
                }
            }

            // ---- slow refresh: monitor list, window rect, pad name ----
            if last_slow_tick.elapsed() >= Duration::from_millis(250) {
                mons = list_monitors(&app);
                if active >= mons.len() {
                    active = 0;
                }
                if let Some(m) = mons.get(active) {
                    mon = *m;
                }
                // Self-heal: keep the overlay exactly on the chosen monitor
                place_overlay(&app, &mon);
                if let Some(w) = read_window(&app) {
                    win = w;
                }
                gamepad_name = active_gamepad_name(&gilrs);
                last_slow_tick = Instant::now();
            }

            // Keep the overlay above other windows even after another app grabs "topmost"
            if last_topmost_tick.elapsed() >= Duration::from_secs(2) {
                if let Some(window) = app.get_webview_window("overlay") {
                    let _ = window.set_always_on_top(true);
                }
                last_topmost_tick = Instant::now();
            }

            // Held scroll binding: one notch every 60ms
            if scroll_dir != 0 && last_scroll.elapsed() >= Duration::from_millis(60) {
                if let Some(ref mut m) = enigo {
                    let _ = m.scroll(scroll_dir, ScrollAxis::Vertical);
                }
                last_scroll = Instant::now();
            }

            // ---- stick math (in the active monitor's logical pixels) ----
            let cfg = shared.config.lock().unwrap().clone();

            // Held D-pad direction repeats while the menu is open (lets sliders be swept)
            if !cfg.menu_open {
                nav_held = None;
            } else if let Some(h) = nav_held.as_mut() {
                if h.2.elapsed() >= Duration::from_millis(350)
                    && h.3.elapsed() >= Duration::from_millis(70)
                {
                    nav_seq = nav_seq.wrapping_add(1);
                    nav_action = h.1.to_string();
                    h.3 = Instant::now();
                }
            }

            let (p_raw_x, p_raw_y, s_raw_x, s_raw_y) = if cfg.swap_sticks {
                (raw_rx, raw_ry, raw_lx, raw_ly)
            } else {
                (raw_lx, raw_ly, raw_rx, raw_ry)
            };

            let (px_t, py_t) = apply_radial_deadzone(p_raw_x, p_raw_y, cfg.deadzone);
            let (sx_t, sy_t) = apply_radial_deadzone(s_raw_x, s_raw_y, cfg.deadzone);

            let sticks_active = px_t.abs() > 0.0001
                || py_t.abs() > 0.0001
                || sx_t.abs() > 0.0001
                || sy_t.abs() > 0.0001;

            // Exponential smoothing (frame-rate independent). Idle sticks reset to neutral.
            let now = Instant::now();
            let dt = now.duration_since(last_tick).as_secs_f32().min(0.1);
            last_tick = now;
            if sticks_active {
                let tau = cfg.smoothing.clamp(0.0, 1.0) * 0.2; // up to 200 ms
                let alpha = if tau < 0.001 {
                    1.0
                } else {
                    1.0 - (-dt / tau).exp()
                };
                sm.0 += (px_t - sm.0) * alpha;
                sm.1 += (py_t - sm.1) * alpha;
                sm.2 += (sx_t - sm.2) * alpha;
                sm.3 += (sy_t - sm.3) * alpha;
            } else {
                sm = (0.0, 0.0, 0.0, 0.0);
            }

            let ms = mon.scale.max(0.01);
            let lw = (mon.w as f64 / ms) as f32;
            let lh = (mon.h as f64 / ms) as f32;
            let center_lx = lw * 0.5;
            let center_ly = lh * 0.5;

            // Primary region radius: 100% touches top & bottom of the screen in a perfect circle
            let primary_radius_l = (lh * 0.5) * (cfg.primary_radius_pct / 100.0);
            let primary_lx = center_lx + sm.0 * primary_radius_l;
            let primary_ly = center_ly + sm.1 * primary_radius_l;

            // Secondary precision cursor anchored around the live primary dot
            let secondary_lx =
                (primary_lx + sm.2 * cfg.secondary_radius_px).clamp(0.0, (lw - 1.0).max(0.0));
            let secondary_ly =
                (primary_ly + sm.3 * cfg.secondary_radius_px).clamp(0.0, (lh - 1.0).max(0.0));

            // ---- move the real OS cursor (only while a stick is deflected) ----
            if sticks_active {
                // Windows/Linux want PHYSICAL desktop pixels; macOS wants points (logical).
                let (os_x, os_y) = if cfg!(target_os = "macos") {
                    (
                        mon.x as f64 / ms + secondary_lx as f64,
                        mon.y as f64 / ms + secondary_ly as f64,
                    )
                } else {
                    (
                        mon.x as f64 + secondary_lx as f64 * ms,
                        mon.y as f64 + secondary_ly as f64 * ms,
                    )
                };
                let target = (os_x.round() as i32, os_y.round() as i32);
                if last_os != Some(target) {
                    if let Some(ref mut m) = enigo {
                        let _ = m.move_mouse(target.0, target.1, Coordinate::Abs);
                    }
                    last_os = Some(target);
                }
            } else {
                last_os = None;
            }

            // ---- convert to window-local PHYSICAL pixels for drawing ----
            // (The page applies the real devicePixelRatio; the scale Rust is told by the OS can
            // disagree with it, which is what made the overlay look off-center.)
            let ws = 1.0f64;
            let mon_to_css = |lx: f32, ly: f32| -> (f32, f32) {
                let phys_x = mon.x as f64 + lx as f64 * ms;
                let phys_y = mon.y as f64 + ly as f64 * ms;
                (
                    ((phys_x - win.x as f64) / ws) as f32,
                    ((phys_y - win.y as f64) / ws) as f32,
                )
            };

            // The drawn crosshair follows the REAL cursor, so it can never disagree with it
            let cursor_phys = enigo.as_ref().and_then(|e| e.location().ok());
            let (secondary_x, secondary_y) = match cursor_phys {
                Some((cx, cy)) => (
                    ((cx as f64 - win.x as f64) / ws) as f32,
                    ((cy as f64 - win.y as f64) / ws) as f32,
                ),
                None => mon_to_css(secondary_lx, secondary_ly),
            };
            let (primary_x, primary_y) = mon_to_css(primary_lx, primary_ly);
            let (center_x, center_y) = mon_to_css(center_lx, center_ly);

            let debug = if cfg.debug {
                Some(DebugInfo {
                    win_x: win.x,
                    win_y: win.y,
                    win_w: win.w,
                    win_h: win.h,
                    win_scale: win.scale,
                    mon_x: mon.x,
                    mon_y: mon.y,
                    mon_w: mon.w,
                    mon_h: mon.h,
                    mon_scale: mon.scale,
                    cursor_x: cursor_phys.map(|c| c.0),
                    cursor_y: cursor_phys.map(|c| c.1),
                })
            } else {
                None
            };

            let telemetry = OverlayTelemetry {
                primary_x,
                primary_y,
                secondary_x,
                secondary_y,
                primary_radius_px: (primary_radius_l as f64 * ms / ws) as f32,
                secondary_radius_px: (cfg.secondary_radius_px as f64 * ms / ws) as f32,
                center_x,
                center_y,
                sticks_active,
                monitor_index: active,
                monitor_count: mons.len().max(1),
                gamepad_name: gamepad_name.clone(),
                menu_open: cfg.menu_open,
                bindings: cfg.bindings.clone(),
                listening: shared.listening.lock().unwrap().clone(),
                bind_seq,
                nav_seq,
                nav_action: nav_action.clone(),
                debug,
            };

            // Only send when something changed (plus a slow heartbeat), not 120 times a second
            let changed = last_telemetry.as_ref() != Some(&telemetry);
            if changed || last_emit.elapsed() >= Duration::from_millis(250) {
                if let Ok(mut slot) = shared.telemetry.lock() {
                    *slot = Some(telemetry.clone());
                }
                let _ = app.emit("cursor-telemetry", telemetry.clone());
                last_emit = Instant::now();
                last_telemetry = Some(telemetry);
            }

            // ~120Hz update cadence
            thread::sleep(Duration::from_millis(8));
        }
    });
}

fn main() {
    let shared = Shared {
        config: Arc::new(Mutex::new(CursorConfig::default())),
        telemetry: Arc::new(Mutex::new(None)),
        listening: Arc::new(Mutex::new(None)),
        switch_requested: Arc::new(AtomicBool::new(false)),
    };
    let loop_shared = shared.clone();

    tauri::Builder::default()
        .manage(AppState { shared })
        .invoke_handler(tauri::generate_handler![
            update_config,
            get_telemetry,
            start_binding,
            switch_monitor,
            quit_app
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            if let Some(window) = handle.get_webview_window("overlay") {
                // Start in click-through desktop mode so user can immediately interact with desktop
                let _ = window.set_ignore_cursor_events(true);
            }
            // The loop sizes and positions the overlay onto the chosen monitor itself
            start_gamepad_loop(handle, loop_shared);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
