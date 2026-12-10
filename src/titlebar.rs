use crate::MainWindow;
use slint::platform::WindowEvent;
use slint::winit_030::winit::dpi::{LogicalPosition, Position};
use slint::winit_030::winit::window::ResizeDirection;
use slint::winit_030::WinitWindowAccessor;
use slint::ComponentHandle;

fn release_pointer_grab(ui: &MainWindow) {
    let w = ui.as_weak();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = w.upgrade() {
            ui.window().dispatch_event(WindowEvent::PointerExited);
        }
    });
}

pub fn bind<F: Fn() + 'static>(ui: &MainWindow, on_close: F) {
    ui.set_is_macos(cfg!(target_os = "macos"));

    {
        let w = ui.as_weak();
        ui.on_titlebar_drag(move || {
            if let Some(ui) = w.upgrade() {
                let _ = ui.window().with_winit_window(|win| {
                    let _ = win.drag_window();
                });
                release_pointer_grab(&ui);
            }
        });
    }

    {
        let w = ui.as_weak();
        ui.on_titlebar_minimize(move || {
            if let Some(ui) = w.upgrade() {
                let _ = ui.window().with_winit_window(|win| {
                    win.set_minimized(true);
                });
            }
        });
    }

    {
        let w = ui.as_weak();
        ui.on_titlebar_toggle_maximize(move || {
            if let Some(ui) = w.upgrade() {
                let mut next = false;
                let _ = ui.window().with_winit_window(|win| {
                    next = !win.is_maximized();
                    win.set_maximized(next);
                });
                ui.set_window_maximized(next);
            }
        });
    }

    {
        let w = ui.as_weak();
        ui.on_titlebar_show_menu(move |x, y| {
            if let Some(ui) = w.upgrade() {
                let _ = ui.window().with_winit_window(|win| {
                    win.show_window_menu(Position::Logical(LogicalPosition::new(x as f64, y as f64)));
                });
                release_pointer_grab(&ui);
            }
        });
    }

    {
        let w = ui.as_weak();
        ui.on_titlebar_resize(move |dir| {
            let rd = match dir {
                0 => ResizeDirection::North,
                1 => ResizeDirection::South,
                2 => ResizeDirection::West,
                3 => ResizeDirection::East,
                4 => ResizeDirection::NorthWest,
                5 => ResizeDirection::NorthEast,
                6 => ResizeDirection::SouthWest,
                7 => ResizeDirection::SouthEast,
                _ => return,
            };
            if let Some(ui) = w.upgrade() {
                let _ = ui.window().with_winit_window(|win| {
                    let _ = win.drag_resize_window(rd);
                });
                release_pointer_grab(&ui);
            }
        });
    }

    ui.on_titlebar_close(on_close);
}
