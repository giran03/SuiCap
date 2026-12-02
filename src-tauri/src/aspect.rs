//! Keeps the main window at one width:height ratio while its edges are dragged.
//!
//! Windows sends `WM_SIZING` with the rectangle the window is about to get; the hook below
//! rewrites it so the *client area* keeps the ratio (a border, if there is one, is left out
//! of the sum). Maximising and snapping do not send it, so they still fill the screen.

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    UI::{
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::{GetClientRect, GetWindowRect, WM_SIZING},
    },
};

/// Width : height of the main window's content.
pub const RATIO: (i32, i32) = (16, 10);
/// Smallest content size, in logical pixels. It has the ratio, so shrinking stops on it.
pub const MIN_SIZE: (f64, f64) = (1280.0, 800.0);

/// Size the window opens at: 1400 wide, with the ratio.
pub const DEFAULT_SIZE: (f64, f64) = (1400.0, 875.0);

const SUBCLASS_ID: usize = 0x5CA9;

// `wParam` of WM_SIZING: which edge or corner is being dragged (WinUser.h, WMSZ_*).
const LEFT: u32 = 1;
const RIGHT: u32 = 2;
const TOP: u32 = 3;
const TOP_LEFT: u32 = 4;
const TOP_RIGHT: u32 = 5;
const BOTTOM: u32 = 6;
const BOTTOM_LEFT: u32 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// `proposed`, resized to the ratio. `frame` is the width and height the window adds around
/// its content. A side drag keeps the other dimension following it; a corner follows
/// whichever direction the pointer moved further. The edge opposite the drag stays put.
pub fn fit(proposed: Bounds, edge: u32, frame: (i32, i32)) -> Bounds {
    let (rw, rh) = RATIO;
    let w = (proposed.right - proposed.left - frame.0).max(1);
    let h = (proposed.bottom - proposed.top - frame.1).max(1);
    let by_width = match edge {
        LEFT | RIGHT => true,
        TOP | BOTTOM => false,
        _ => w * rh >= h * rw,
    };
    let mut out = proposed;
    if by_width {
        let height = (w * rh + rw / 2) / rw + frame.1;
        if matches!(edge, TOP_LEFT | TOP_RIGHT) {
            out.top = out.bottom - height;
        } else {
            out.bottom = out.top + height;
        }
    } else {
        let width = (h * rw + rh / 2) / rh + frame.0;
        if matches!(edge, TOP_LEFT | LEFT | BOTTOM_LEFT) {
            out.left = out.right - width;
        } else {
            out.right = out.left + width;
        }
    }
    out
}

unsafe extern "system" fn sizing(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if msg == WM_SIZING && lparam.0 != 0 {
        // SAFETY: for WM_SIZING, `lparam` points to the window's RECT, valid and writable
        // for the duration of the message. The window handle is the one we subclassed.
        unsafe {
            let rect = &mut *(lparam.0 as *mut RECT);
            let (mut window, mut client) = (RECT::default(), RECT::default());
            let frame = if GetWindowRect(hwnd, &mut window).is_ok() && GetClientRect(hwnd, &mut client).is_ok() {
                (
                    (window.right - window.left) - (client.right - client.left),
                    (window.bottom - window.top) - (client.bottom - client.top),
                )
            } else {
                (0, 0)
            };
            let b = fit(
                Bounds {
                    left: rect.left,
                    top: rect.top,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                wparam.0 as u32,
                frame,
            );
            (rect.left, rect.top, rect.right, rect.bottom) = (b.left, b.top, b.right, b.bottom);
        }
        return LRESULT(1);
    }
    // SAFETY: passes the message on, unchanged, to the next handler in the chain.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Locks `window` to [`RATIO`] while it is resized by dragging.
pub fn lock(window: &tauri::WebviewWindow) {
    let Ok(handle) = window.hwnd() else { return };
    // SAFETY: a valid top-level window of this process; `sizing` is a plain function that
    // outlives the window.
    unsafe {
        let _ = SetWindowSubclass(HWND(handle.0), Some(sizing), SUBCLASS_ID, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Bounds = Bounds {
        left: 100,
        top: 100,
        right: 1380,
        bottom: 900,
    };

    fn size(b: Bounds) -> (i32, i32) {
        (b.right - b.left, b.bottom - b.top)
    }

    #[test]
    fn dragging_a_side_moves_the_other_dimension_with_it() {
        let wider = Bounds { right: 1580, ..START };
        let r = fit(wider, RIGHT, (0, 0));
        assert_eq!(size(r), (1480, 925));
        assert_eq!((r.left, r.top), (100, 100), "the far corner stays put");
        let taller = Bounds { bottom: 1000, ..START };
        let r = fit(taller, BOTTOM, (0, 0));
        assert_eq!(size(r), (1440, 900));
        let left = Bounds { left: 0, ..START };
        let r = fit(left, LEFT, (0, 0));
        assert_eq!((r.right, r.top), (1380, 100));
        assert_eq!(size(r), (1380, 863));
    }

    #[test]
    fn dragging_the_top_keeps_the_bottom_and_the_left() {
        let r = fit(Bounds { top: 0, ..START }, TOP, (0, 0));
        assert_eq!((r.bottom, r.left), (900, 100));
        assert_eq!(size(r), (1440, 900));
    }

    #[test]
    fn a_corner_follows_the_direction_moved_further() {
        // Mostly wider.
        let r = fit(
            Bounds {
                right: 1680,
                bottom: 840,
                ..START
            },
            8,
            (0, 0),
        );
        assert_eq!(size(r), (1580, 988));
        // Mostly taller.
        let r = fit(
            Bounds {
                right: 1400,
                bottom: 1100,
                ..START
            },
            8,
            (0, 0),
        );
        assert_eq!(size(r), (1600, 1000));
        // A top-left drag keeps the bottom-right corner.
        let r = fit(
            Bounds {
                left: 0,
                top: 50,
                ..START
            },
            TOP_LEFT,
            (0, 0),
        );
        assert_eq!((r.right, r.bottom), (1380, 900));
    }

    #[test]
    fn a_window_frame_is_left_out_of_the_ratio() {
        let r = fit(Bounds { right: 1596, ..START }, RIGHT, (16, 39));
        let (w, h) = size(r);
        // Whole pixels: the height is rounded, so the ratio holds to within one pixel of it.
        assert!(
            ((w - 16) * 10 - (h - 39) * 16).abs() <= 8,
            "the content has the ratio: {w}x{h}"
        );
    }

    #[test]
    fn the_opening_size_has_the_ratio_and_is_not_below_the_minimum() {
        assert_eq!(DEFAULT_SIZE.0 * f64::from(RATIO.1), DEFAULT_SIZE.1 * f64::from(RATIO.0));
        assert!(DEFAULT_SIZE.0 >= MIN_SIZE.0 && DEFAULT_SIZE.1 >= MIN_SIZE.1);
    }

    #[test]
    fn the_smallest_size_already_has_the_ratio() {
        assert_eq!(MIN_SIZE.0 * f64::from(RATIO.1), MIN_SIZE.1 * f64::from(RATIO.0));
        let r = fit(START, RIGHT, (0, 0));
        assert_eq!(size(r), (1280, 800), "a size that is right is left alone");
    }
}
