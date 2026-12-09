#[cfg(not(target_arch = "wasm32"))]
fn main() {
    guyu_console::run_desktop();
}

#[cfg(target_arch = "wasm32")]
fn main() {}
