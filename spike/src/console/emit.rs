use laravel::broadcast;
use laravel::console::{Console, command};
use serde_json::json;

/// Broadcast three assistant messages on the public `run.spike` channel, 1 s apart.
#[command("spike:emit")]
async fn emit(console: &mut Console) -> laravel::Result<()> {
    for n in 1..=3 {
        broadcast::public("run.spike")
            .send_now("message", json!({"id": format!("e{n}"), "role": "assistant", "text": format!("step {n}")}))
            .await?;
        console.info(format!("sent step {n}"));
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    Ok(())
}
