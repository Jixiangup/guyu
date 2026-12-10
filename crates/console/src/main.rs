#[cfg(not(target_arch = "wasm32"))]
fn main() {
    console::run_desktop();
}

#[cfg(target_arch = "wasm32")]
fn main() {}
