use crate::{MainWindow, M3};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const REVEAL_DURATION_SECS: f32 = 0.4;
const FEATHER_PX: f32 = 1.5;

#[derive(Clone, Default)]
pub struct ThemeRevealController {
    active: Rc<RefCell<Option<Timer>>>,
}

impl ThemeRevealController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn trigger(&self, ui: &MainWindow, origin_x: f32, origin_y: f32, new_light: bool) {
        if let Some(prev) = self.active.borrow_mut().take() {
            prev.stop();
        }

        let m3 = ui.global::<M3>();
        if !m3.get_animations_enabled() {
            ui.set_theme_reveal_active(false);
            ui.set_theme_reveal_image(Image::default());
            m3.set_light_mode(new_light);
            return;
        }

        ui.set_theme_reveal_active(false);
        let Ok(buffer) = ui.window().take_snapshot() else {
            m3.set_light_mode(new_light);
            return;
        };

        let width = buffer.width() as usize;
        let height = buffer.height() as usize;
        if width == 0 || height == 0 {
            m3.set_light_mode(new_light);
            return;
        }

        let scale = ui.window().scale_factor().max(1.0);
        let cx = (origin_x * scale).clamp(0.0, width as f32);
        let cy = (origin_y * scale).clamp(0.0, height as f32);
        let max_dx = cx.max(width as f32 - cx);
        let max_dy = cy.max(height as f32 - cy);
        let max_radius = max_dx.hypot(max_dy) + FEATHER_PX;

        let orig_alpha: Vec<u8> = buffer.as_slice().iter().map(|p| p.a).collect();
        ui.set_theme_reveal_image(Image::from_rgba8(buffer.clone()));
        ui.set_theme_reveal_active(true);
        m3.set_light_mode(new_light);

        let state = Rc::new(RefCell::new(Some(RevealState {
            buffer,
            orig_alpha,
            width,
            height,
            cx,
            cy,
            max_radius,
            prev_radius: 0.0,
            started: Instant::now(),
        })));

        let ui_weak = ui.as_weak();
        let active_slot = self.active.clone();
        let timer = Timer::default();
        timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let Some(ui) = ui_weak.upgrade() else {
                *state.borrow_mut() = None;
                if let Some(t) = active_slot.borrow_mut().take() {
                    t.stop();
                }
                return;
            };

            let mut guard = state.borrow_mut();
            let Some(st) = guard.as_mut() else {
                return;
            };

            let t = (st.started.elapsed().as_secs_f32() / REVEAL_DURATION_SECS).clamp(0.0, 1.0);
            if t >= 1.0 {
                *guard = None;
                drop(guard);
                ui.set_theme_reveal_active(false);
                ui.set_theme_reveal_image(Image::default());
                if let Some(t) = active_slot.borrow_mut().take() {
                    t.stop();
                }
                return;
            }

            let radius = st.max_radius * ease_in_out(t);
            apply_circular_cutout(st, radius);
            ui.set_theme_reveal_image(Image::from_rgba8(st.buffer.clone()));
        });

        *self.active.borrow_mut() = Some(timer);
    }
}

struct RevealState {
    buffer: SharedPixelBuffer<Rgba8Pixel>,
    orig_alpha: Vec<u8>,
    width: usize,
    height: usize,
    cx: f32,
    cy: f32,
    max_radius: f32,
    prev_radius: f32,
    started: Instant,
}

fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

fn apply_circular_cutout(st: &mut RevealState, radius: f32) {
    let inner_r = (radius - FEATHER_PX).max(0.0);
    let inner_sq = inner_r * inner_r;
    let outer_sq = radius * radius;
    let skip_r = (st.prev_radius - FEATHER_PX - 1.0).max(0.0);
    let skip_sq = skip_r * skip_r;

    let min_x = (st.cx - radius).floor().max(0.0) as usize;
    let max_x = ((st.cx + radius).ceil() as usize).min(st.width.saturating_sub(1));
    let min_y = (st.cy - radius).floor().max(0.0) as usize;
    let max_y = ((st.cy + radius).ceil() as usize).min(st.height.saturating_sub(1));

    let pixels = st.buffer.make_mut_slice();
    let width = st.width;

    for y in min_y..=max_y {
        let dy = y as f32 + 0.5 - st.cy;
        let dy_sq = dy * dy;
        let row_offset = y * width;
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - st.cx;
            let dist_sq = dx * dx + dy_sq;
            if dist_sq > outer_sq || dist_sq < skip_sq {
                continue;
            }
            let idx = row_offset + x;
            if dist_sq <= inner_sq {
                pixels[idx].a = 0;
            } else {
                let dist = dist_sq.sqrt();
                let factor = ((dist - inner_r) / FEATHER_PX).clamp(0.0, 1.0);
                pixels[idx].a = (st.orig_alpha[idx] as f32 * factor).round() as u8;
            }
        }
    }

    st.prev_radius = radius;
}
