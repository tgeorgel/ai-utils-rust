use laravel::inertia::{self, Page, props};

pub async fn show() -> Page {
    inertia::render("Term", props! { wsUrl => "ws://127.0.0.1:8782" })
}
