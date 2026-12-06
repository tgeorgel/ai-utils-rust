use std::io::{Read, Write};

use futures_util::{SinkExt, StreamExt};
use laravel::console::{Console, command};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// Serve `bash -l` in a PTY over a websocket on 127.0.0.1:PORT (one PTY per connection).
/// Text frames are keystrokes; a text frame `\x01resize:COLS,ROWS` resizes.
#[command("spike:pty")]
async fn pty(#[arg(long, default_value_t = 8782)] port: u16, console: &mut Console) -> laravel::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    console.info(format!("pty websocket on ws://127.0.0.1:{port}"));
    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(async move {
            if let Err(e) = session(stream).await {
                eprintln!("pty session ended: {e}");
            }
        });
    }
}

async fn session(stream: tokio::net::TcpStream) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let ws = tokio_tungstenite::accept_async(stream).await?;
    let (mut tx, mut rx) = ws.split();
    let pair = native_pty_system().openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })?;
    let mut cmd = CommandBuilder::new("bash");
    cmd.arg("-l");
    cmd.env("TERM", "xterm-256color");
    let mut child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || out_tx.blocking_send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    loop {
        tokio::select! {
            out = out_rx.recv() => match out {
                Some(bytes) => tx.send(Message::Binary(bytes.into())).await?,
                None => break,
            },
            msg = rx.next() => match msg {
                Some(Ok(Message::Text(t))) => {
                    if let Some(size) = t.strip_prefix("\u{1}resize:") {
                        if let Some((c, r)) = size.split_once(',') {
                            pair.master.resize(PtySize { cols: c.parse()?, rows: r.parse()?, pixel_width: 0, pixel_height: 0 })?;
                        }
                    } else {
                        writer.write_all(t.as_bytes())?;
                    }
                }
                Some(Ok(Message::Binary(b))) => writer.write_all(&b)?,
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
        }
    }
    let _ = child.kill();
    Ok(())
}
