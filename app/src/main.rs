#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use interface::UiState;
use platform::{
    CursorKind, InkTrailStyle, Key, Modifiers, MouseEvent, Painter, PointerEvent, PointerResult, WindowHandler,
};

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

    fn next_timer_ms(&self) -> Option<u32> {
        self.ui.next_timer_ms()
    }

    fn on_timer(&mut self) -> bool {
        self.ui.on_timer()
    }

    fn on_wake(&mut self) -> bool {
        self.ui.on_wake()
    }

    fn on_focus_change(&mut self, focused: bool) -> bool {
        self.ui.on_focus_change(focused)
    }

    fn on_minimized(&mut self, minimized: bool) {
        self.ui.on_minimized(minimized);
    }

    fn on_touch_cancel(&mut self) -> bool {
        self.ui.on_touch_cancel()
    }

    fn on_files_dropped(&mut self, paths: Vec<PathBuf>) -> bool {
        self.ui.on_files_dropped(paths)
    }

    fn ink_trail_style(&self) -> Option<InkTrailStyle> {
        self.ui.ink_trail_style()
    }

    fn cursor_at(&self, x: f32, y: f32) -> CursorKind {
        self.ui.cursor_at(x, y)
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

    fn title_bar_height(&self) -> f32 {
        self.ui.title_bar_height()
    }

    fn caption_buttons_width(&self) -> f32 {
        self.ui.caption_buttons_width()
    }

    fn is_dark_theme(&self) -> bool {
        self.ui.theme.is_dark
    }
}

/// Guarda los cierres inesperados en la carpeta de registros para poder diagnosticarlos.
fn install_panic_log() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let dir = graphite_core::logs_dir();
        let _ = std::fs::create_dir_all(&dir);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let backtrace = std::backtrace::Backtrace::force_capture();
        let text = format!(
            "GraphitePDF {}\n{info}\n\n{backtrace}\n",
            env!("CARGO_PKG_VERSION")
        );
        let _ = std::fs::write(dir.join(format!("crash-{stamp}.txt")), text);
        default_hook(info);
    }));
}

fn main() {
    install_panic_log();
    let startup_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    // Una sola instancia: si ya hay una abierta, le pasamos los archivos y salimos
    if platform::forward_to_running_instance(&startup_paths) {
        return;
    }

    let mut ui = UiState::new();
    if !startup_paths.is_empty() {
        ui.queue_open_paths(startup_paths);
    }

    let app = GraphiteApp { ui };
    if let Err(err) = platform::run_window("GraphitePDF", app) {
        eprintln!("Error al iniciar la ventana: {err}");
    }
}
