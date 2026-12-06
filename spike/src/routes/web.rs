use laravel::http::middleware::PreventRequestForgery;
use laravel::prelude::*;

use crate::http::handlers::{chat, term, welcome};

pub fn routes(route: &mut Router) {
    route.get("/", welcome::show);
    route.get("/chat", chat::show);
    route.get("/term", term::show);

    route
        .fallback(async || laravel::abort(404))
        .without_middleware::<PreventRequestForgery>();
}
