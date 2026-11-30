//! Where the panel goes: next to the tray icon, on the side of the screen the taskbar is on,
//! inside the monitor's work area. Works in physical pixels with the tray monitor's scale.

use tauri::{AppHandle, Monitor, PhysicalPosition, PhysicalSize};

/// Gap between the panel and the taskbar / screen edges, in logical px (Windows 11 flyouts use 12).
const GAP: f64 = 12.0;

/// The tray icon's rect in physical px.
#[derive(Clone, Copy, Debug)]
pub struct Anchor { pub x: f64, pub y: f64, pub w: f64, pub h: f64 }

impl Anchor {
    pub fn from_rect(r: &tauri::Rect) -> Anchor {
        // Tray rects are physical; the scale passed here is only used for logical ones.
        let p = r.position.to_physical::<f64>(1.0);
        let s = r.size.to_physical::<f64>(1.0);
        Anchor { x: p.x, y: p.y, w: s.width, h: s.height }
    }
    fn center(&self) -> (f64, f64) { (self.x + self.w / 2.0, self.y + self.h / 2.0) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Edge { Bottom, Top, Left, Right }

/// Position and size for a panel of `width` x `height` logical px.
pub fn frame(app: &AppHandle, anchor: Option<Anchor>, width: f64, height: f64)
    -> Option<(PhysicalPosition<i32>, PhysicalSize<u32>)> {
    let monitor = anchor
        .and_then(|a| { let (x, y) = a.center(); app.monitor_from_point(x, y).ok().flatten() })
        .or_else(|| app.primary_monitor().ok().flatten())?;
    Some(compute(&monitor, anchor, width, height))
}

fn compute(m: &Monitor, anchor: Option<Anchor>, width: f64, height: f64) -> (PhysicalPosition<i32>, PhysicalSize<u32>) {
    let scale = m.scale_factor();
    let (mx, my) = (m.position().x as f64, m.position().y as f64);
    let (mw, mh) = (m.size().width as f64, m.size().height as f64);
    let wa = m.work_area();
    let (ax, ay) = (wa.position.x as f64, wa.position.y as f64);
    let (aw, ah) = (wa.size.width as f64, wa.size.height as f64);
    let gap = GAP * scale;
    let w = (width * scale).round();
    let h = (height * scale).round().min(ah - 2.0 * gap).max(1.0);

    // The work area is the monitor minus the taskbar: the side it lost is the taskbar's.
    let edge = if ay > my + 1.0 {
        Edge::Top
    } else if ax > mx + 1.0 {
        Edge::Left
    } else if ax + aw < mx + mw - 1.0 {
        Edge::Right
    } else if ay + ah < my + mh - 1.0 {
        Edge::Bottom
    } else if let Some(a) = anchor {
        // Auto-hidden taskbar: go by where the icon is.
        let (cx, cy) = a.center();
        let d = [(cy - my, Edge::Top), (my + mh - cy, Edge::Bottom), (cx - mx, Edge::Left), (mx + mw - cx, Edge::Right)];
        d.iter().min_by(|p, q| p.0.total_cmp(&q.0)).map(|p| p.1).unwrap_or(Edge::Bottom)
    } else {
        Edge::Bottom
    };

    let clamp_x = |x: f64| x.min(ax + aw - w - gap).max(ax + gap);
    let clamp_y = |y: f64| y.min(ay + ah - h - gap).max(ay + gap);
    // Without an icon rect (second launch, demo): the corner where the tray usually is.
    let (cx, cy) = anchor.map(|a| a.center()).unwrap_or((ax + aw, ay + ah));
    let (x, y) = match edge {
        Edge::Bottom => (clamp_x(cx - w / 2.0), ay + ah - h - gap),
        Edge::Top => (clamp_x(cx - w / 2.0), ay + gap),
        Edge::Left => (ax + gap, clamp_y(cy - h / 2.0)),
        Edge::Right => (ax + aw - w - gap, clamp_y(cy - h / 2.0)),
    };
    (PhysicalPosition::new(x.round() as i32, y.round() as i32), PhysicalSize::new(w as u32, h as u32))
}
