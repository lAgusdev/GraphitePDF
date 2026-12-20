#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use interface::UiState;
use platform::{Key, Modifiers, MouseEvent, Painter, PointerEvent, PointerResult, WindowHandler};

struct GraphiteApp {
    ui: UiState,
}

impl WindowHandler for GraphiteApp {
    fn on_paint(&mut self, painter: &mut Painter) {
        self.ui.draw(painter);
    }

    fn on_mouse(&mut self, event: MouseEvent) -> bool {
        self.ui.on_mouse(event)
    }

    fn on_key(&mut self, key: Key, mods: Modifiers) -> bool {
        self.ui.on_key(key, mods)
    }

    fn on_char(&mut self, ch: char) -> bool {
        self.ui.on_char(ch)
    }

    fn on_pointer(&mut self, event: PointerEvent) -> PointerResult {
        self.ui.on_pointer(event)
    }

    fn on_tick(&mut self) -> bool {
        self.ui.on_tick()
    }

    fn tick_animation(&mut self) -> bool {
        self.ui.tick_animation()
    }

    fn has_active_animation(&self) -> bool {
        self.ui.has_active_animation()
    }

    fn wants_fullscreen(&self) -> bool {
        self.ui.presentation_mode
    }

    fn on_close_request(&mut self) -> bool {
        self.ui.on_close_request()
    }

    fn wants_close(&self) -> bool {
        self.ui.wants_close
    }
}

fn main() {
    let mut ui = UiState::new();
    let startup_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if !startup_paths.is_empty() {
        ui.queue_open_paths(startup_paths);
    }

    let app = GraphiteApp { ui };
    if let Err(err) = platform::run_window("GraphitePDF", app) {
        eprintln!("Error al iniciar la ventana: {err}");
    }
}
