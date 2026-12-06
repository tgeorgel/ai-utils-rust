use laravel::inertia::{self, Page, props};
use serde_json::json;

pub async fn show() -> Page {
    inertia::render(
        "Chat",
        props! { messages => vec![json!({"id": "m0", "role": "user", "text": "start the run"})] },
    )
}
