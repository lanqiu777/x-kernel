//! Exercise real HTTP without relying on remote credentials.
use anyhow::Result;
use serde_json::json;
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};
use x_model::{Client, Model, Request, Update};

#[tokio::test]
async fn retry_a_refusal_but_never_retry_a_partial_stream() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let profile = serde_json::from_value(json!({
        "provider":"deepseek","model":"fixture","endpoint":format!("http://{}",listener.local_addr()?)
    }))?;
    let client = Client::new(profile, String::new())?;
    let server = tokio::spawn(async move {
        let mut count = 0;
        while let Ok(Ok((socket, _))) = timeout(Duration::from_secs(2), listener.accept()).await {
            let mut reader = BufReader::new(socket);
            let mut length = 0;
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).await?;
                anyhow::ensure!(n > 0, "unexpected EOF");
                if line == "\r\n" {
                    break;
                }
                if let Some(n) = line.to_lowercase().strip_prefix("content-length: ") {
                    length = n.trim().parse()?;
                }
            }
            let mut request = vec![0; length];
            reader.read_exact(&mut request).await?;
            count += 1;
            let (status, body) = match count {
                1 => ("429 Too Many Requests", ""),
                2 => (
                    "200 OK",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n",
                ),
                _ => ("400 Bad Request", ""),
            };
            let headers = format!(
                "HTTP/1.1 {status}\r\nConnection: close\r\nRetry-After: 0\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            reader.get_mut().write_all(headers.as_bytes()).await?;
            reader.get_mut().write_all(body.as_bytes()).await?;
            reader.get_mut().shutdown().await?;
        }
        Ok::<_, anyhow::Error>(count)
    });
    let mut request = Request::default();
    request.options.stream = true;
    request.options.retries = 3;
    let mut events = vec![];
    let error = timeout(
        Duration::from_secs(5),
        client.generate(&request, &mut |event| events.push(event)),
    )
    .await?
    .unwrap_err();
    assert_eq!(error.to_string(), "truncated stream");
    assert_eq!(events, vec![Update::Text("hello".into())]);
    assert_eq!(server.await??, 2);
    Ok(())
}
