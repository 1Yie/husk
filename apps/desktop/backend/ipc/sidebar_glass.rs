//! Window-local native backdrop for the React application shell.

#[cfg(target_os = "macos")]
pub mod macos;

use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Surface {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub viewport_width: f64,
    pub viewport_height: f64,
    pub background: [f64; 3],
    pub dark: bool,
}

impl Surface {
    fn validate(&self) -> Result<(), String> {
        if ![
            self.x,
            self.y,
            self.width,
            self.height,
            self.viewport_width,
            self.viewport_height,
        ]
        .iter()
        .all(|v| v.is_finite() && v.abs() <= 100_000.0)
            || self.width < 0.0
            || self.height < 0.0
            || self.viewport_width <= 0.0
            || self.viewport_height <= 0.0
            || !self
                .background
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        {
            return Err("invalid sidebar glass surface".into());
        }
        Ok(())
    }

    /// Whether this surface spans the entire WebView viewport (within subpixel
    /// rounding tolerance, e.g. fractional DPR `getBoundingClientRect` vs
    /// integer `innerWidth`). Full-viewport surfaces track window resizes
    /// natively via AppKit autoresizing instead of lagging behind async IPC.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn fills_viewport(&self) -> bool {
        let tol_x = 0.5_f64.min(self.viewport_width * 0.01);
        let tol_y = 0.5_f64.min(self.viewport_height * 0.01);
        self.width > 0.0
            && self.height > 0.0
            && self.x <= tol_x
            && self.y <= tol_y
            && self.x + self.width >= self.viewport_width - tol_x
            && self.y + self.height >= self.viewport_height - tol_y
    }

    /// CSS viewport coordinates become WebView-local AppKit points, never pixels.
    fn clipped(&self, width: f64, height: f64, flipped: bool) -> [f64; 4] {
        let width = width.max(0.0);
        let height = height.max(0.0);
        let sx = width / self.viewport_width;
        let sy = height / self.viewport_height;
        let x = (self.x * sx).clamp(0.0, width);
        let top = (self.y * sy).clamp(0.0, height);
        let right = ((self.x + self.width) * sx).clamp(x, width);
        let bottom = ((self.y + self.height) * sy).clamp(top, height);
        [
            x,
            if flipped { top } else { height - bottom },
            right - x,
            bottom - top,
        ]
    }
}

#[tauri::command]
pub async fn sidebar_glass_update(
    window: tauri::Webview,
    revision: f64,
    surface: Option<Surface>,
) -> Result<bool, String> {
    super::local_application(&window)?;
    if !revision.is_finite() || !(0.0..=1e16).contains(&revision) {
        return Err("invalid sidebar glass revision".into());
    }
    if let Some(surface) = &surface {
        surface.validate()?;
    }
    #[cfg(target_os = "macos")]
    {
        let (send, receive) = tokio::sync::oneshot::channel();
        window
            .with_webview(move |webview| {
                // SAFETY: Tauri lends the WKWebView on the main thread for this callback.
                let result = unsafe { macos::update(webview.inner().cast(), revision, surface) };
                let _ = send.send(result);
            })
            .map_err(|e| e.to_string())?;
        receive.await.map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface() -> Surface {
        Surface {
            x: 0.0,
            y: 20.0,
            width: 240.0,
            height: 580.0,
            viewport_width: 1000.0,
            viewport_height: 600.0,
            background: [1.0; 3],
            dark: false,
        }
    }

    #[test]
    fn geometry_uses_points_and_clips_to_the_webview() {
        let mut s = surface();
        assert_eq!(s.clipped(1000.0, 600.0, false), [0.0, 0.0, 240.0, 580.0]);
        assert_eq!(s.clipped(500.0, 300.0, true), [0.0, 10.0, 120.0, 290.0]);
        s.x = -40.0;
        s.height = 1000.0;
        assert_eq!(s.clipped(1000.0, 600.0, false), [0.0, 0.0, 200.0, 580.0]);
        s.width = 0.0;
        assert_eq!(s.clipped(1000.0, 600.0, false)[2], 0.0);
        assert_eq!(s.clipped(-10.0, -20.0, false), [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn rejects_nonfinite_geometry_and_out_of_range_colours() {
        let mut s = surface();
        s.x = f64::NAN;
        assert!(s.validate().is_err());
        s.x = 0.0;
        s.background[1] = 1.01;
        assert!(s.validate().is_err());
        s.background[1] = 0.5;
        s.viewport_width = 0.0;
        assert!(s.validate().is_err());
    }

    #[test]
    fn detects_full_viewport_and_partial_surfaces() {
        let full = Surface {
            x: 0.0,
            y: 0.0,
            width: 1280.0,
            height: 840.0,
            viewport_width: 1280.0,
            viewport_height: 840.0,
            background: [1.0; 3],
            dark: false,
        };
        assert!(full.fills_viewport());

        // Subpixel DPR rounding from `getBoundingClientRect()` vs integer `innerWidth`.
        let subpixel = Surface {
            width: 1279.67,
            height: 839.75,
            ..full.clone()
        };
        assert!(subpixel.fills_viewport());

        // Partial sidebar surface or zero-sized surface must not use full autoresizing.
        assert!(!surface().fills_viewport());
        assert!(!Surface {
            width: 0.0,
            ..full
        }
        .fills_viewport());
    }
}
