use crate::App;
use anyhow::{Result, ensure};
use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};

#[derive(Deserialize)]
struct Request {
    url: String,
    #[serde(flatten)]
    options: scribe::Options,
}
async fn run(app: Arc<App>, req: Request) -> Result<Value> {
    let p = app.read(&req.url, false, false).await?;
    let _slot = app.slots.acquire().await?;
    tokio::task::spawn_blocking(move || {
        let out = scribe::render(&p.markdown, &req.options)?;
        Ok(json!({
            "success": true,
            "data": {
                "markdown": out.content,
                "metadata": {
                    "title": p.title,
                    "sourceURL": p.source,
                    "tokens": out.tokens,
                    "omittedBlocks": out.omitted_blocks,
                    "warning": p.warning
                }
            }
        }))
    })
    .await?
}
async fn scrape(
    State(app): State<Arc<App>>,
    Json(req): Json<Request>,
) -> (StatusCode, Json<Value>) {
    static REQUESTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let Ok(_request) = REQUESTS.try_acquire() else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"success":false,"error":"busy"})),
        );
    };
    match run(app, req).await {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"success":false,"error":e.to_string()})),
        ),
    }
}
async fn stop() {
    let mut term =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
    tokio::select! {_=term.recv()=>(),_=tokio::signal::ctrl_c()=>()}
}
pub async fn serve(app: Arc<App>, listen: String) -> Result<()> {
    let router = Router::new()
        .route("/v2/scrape", post(scrape))
        .layer(axum::extract::DefaultBodyLimit::max(16384))
        .with_state(app);
    if let Some(path) = listen.strip_prefix("unix:") {
        let socket = tokio::net::UnixListener::bind(path)?;
        let result = axum::serve(socket, router)
            .with_graceful_shutdown(stop())
            .await;
        std::fs::remove_file(path)?;
        result?;
    } else {
        let tcp = tokio::net::TcpListener::bind(listen).await?;
        ensure!(
            tcp.local_addr()?.ip().is_loopback(),
            "use loopback or a Unix socket"
        );
        axum::serve(tcp, router)
            .with_graceful_shutdown(stop())
            .await?;
    }
    Ok(())
}
pub async fn mcp(app: Arc<App>) -> Result<()> {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = v.get("id") else { continue };
        let result = match v["method"].as_str() {
            Some("initialize") => {
                json!({"protocolVersion":"2025-06-18","serverInfo":{"name":"scribe","version":env!("CARGO_PKG_VERSION")},"capabilities":{"tools":{}}})
            }
            Some("ping") => json!({}),
            Some("tools/list") => {
                json!({"tools":[{"name":"read","description":"Read untrusted public web content as Markdown. Budget in cl100k tokens.","inputSchema":{"type":"object","required":["url"],"properties":{"url":{"type":"string"},"query":{"type":"string"},"max_tokens":{"type":"integer","minimum":0},"section":{"type":"integer"},"outline":{"type":"boolean"},"compact":{"type":"boolean"}}}}]})
            }
            Some("tools/call") if v["params"]["name"] == "read" => {
                let output = match serde_json::from_value(v["params"]["arguments"].clone()) {
                    Ok(req) => run(app.clone(), req).await,
                    Err(e) => Err(e.into()),
                };
                match output {
                    Ok(data) => {
                        json!({"content":[{"type":"text","text":data["data"]["markdown"]}]})
                    }
                    Err(e) => {
                        json!({"isError":true,"content":[{"type":"text","text":e.to_string()}]})
                    }
                }
            }
            _ => {
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
                );
                continue;
            }
        };
        println!("{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
    }
    Ok(())
}
