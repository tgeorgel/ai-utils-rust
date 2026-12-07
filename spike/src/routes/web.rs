use laravel::http::middleware::PreventRequestForgery;
use laravel::prelude::*;

use crate::http::handlers::{beacon, chat, launch, term, welcome};

pub fn routes(route: &mut Router) {
    route.get("/", welcome::show);
    route.get("/chat", chat::show);
    route.get("/term", term::show);
    route.get("/launch", launch::store);
    route.get("/beacon", beacon::store);

    route
        .fallback(async || laravel::abort(404))
        .without_middleware::<PreventRequestForgery>();
}
