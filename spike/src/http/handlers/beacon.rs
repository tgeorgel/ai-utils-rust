use laravel::prelude::*;

#[laravel::query]
pub struct Beacon {
    page: Option<String>,
    echo: Option<String>,
    messages: Option<u32>,
    ua: Option<String>,
    shell_output: Option<String>,
    cols: Option<u32>,
    rows: Option<u32>,
}

/// Spike only: pages report what they rendered, so a webview can be checked without eyes.
pub async fn store(Query(b): Query<Beacon>) -> &'static str {
    eprintln!(
        "BEACON page={:?} echo={:?} messages={:?} shell_output={:?} cols={:?} rows={:?} ua={:?}",
        b.page, b.echo, b.messages, b.shell_output, b.cols, b.rows, b.ua
    );
    "ok"
}
