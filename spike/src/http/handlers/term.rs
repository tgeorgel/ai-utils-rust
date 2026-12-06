use laravel::inertia::{self, Page, props};

pub async fn show() -> Page {
    let port = std::env::var("PTY_PORT").unwrap_or_else(|_| "8782".into());
    inertia::render("Term", props! { wsUrl => format!("ws://127.0.0.1:{port}") })
}
