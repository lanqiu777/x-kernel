//! Per-session deployment presets. The same x-model negotiation and HTTP
//! transport are used by the connection test and real runs.
mod capabilities;
mod store;
pub use store::Providers;

use crate::{
    api::{ApiResult as Result, Error},
    sessions::Studio,
};
use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use x_app::Application;
use x_model::{Client, Model, Options, Profile, Request};

type Input<T> = std::result::Result<Json<T>, JsonRejection>;
type App = State<Arc<Studio>>;
type Reply = Result<Json<Value>>;

pub fn routes() -> Router<Arc<Studio>> {
    Router::new()
        .route("/api/providers", get(list).post(create))
        .route("/api/providers/capabilities", post(capabilities::draft))
        .route(
            "/api/providers/{id}/capabilities",
            post(capabilities::saved),
        )
        .route("/api/providers/test", post(test_draft))
        .route("/api/providers/{id}/test", post(test_saved))
        .route("/api/providers/{id}/key", post(key))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    #[serde(default)]
    name: String,
    model: Profile,
    #[serde(default)]
    options: Options,
    #[serde(default)]
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credential {
    key: String,
}

fn invalid() -> Error {
    Error(
        StatusCode::BAD_REQUEST,
        "请检查模型名、协议和完整端点地址。仅本机允许 HTTP，地址不能包含密钥、查询参数或片段。",
    )
}

// x-model checks credentials and hosts on every profile. Studio also
// excludes version queries and empty userinfo from browser-visible URLs.
fn valid_url(url: &str) -> bool {
    !url.contains(['?', '#', '@', '\\']) && !url.contains(char::is_whitespace)
}

fn validate_key(key: &str, public: &impl Serialize) -> Result<()> {
    if key.len() > 8192 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error(StatusCode::BAD_REQUEST, "API Key 含空白或无效字符"));
    }
    // Catch accidental duplication in visible fields, e.g. a pasted endpoint.
    if key.len() >= 8
        && serde_json::to_string(public)
            .map_err(|_| invalid())?
            .contains(key)
    {
        return Err(Error(StatusCode::BAD_REQUEST, "请只在密钥框内填写 API Key"));
    }
    Ok(())
}

impl Draft {
    fn validate_target(&self) -> Result<()> {
        if !valid_url(&self.model.endpoint) {
            return Err(invalid());
        }
        validate_key(&self.key, &(&self.name, &self.model, &self.options))?;
        Ok(())
    }

    fn validate(&self, base: &Application) -> Result<()> {
        self.validate_target()?;
        self.apply(base)?;
        Ok(())
    }

    fn apply(&self, base: &Application) -> Result<Application> {
        base.with_model(self.model.clone(), self.options.clone(), self.key.clone())
            .map_err(|e| {
                let hint = match e.root_cause().to_string().as_str() {
                    "reasoning summary requires thinking" => "关闭推理后无法显示推理摘要",
                    "reasoning summary unavailable on this chat deployment" => {
                        "当前 Chat 部署没有公开推理摘要"
                    }
                    "messages summary requires adaptive thinking" => {
                        "Messages 摘要需要指定推理档位"
                    }
                    "tools disabled" => "当前团队需要工具调用，请启用工具能力或选择其他模型",
                    "streaming disabled" => "当前配置没有声明流式能力",
                    "unsupported built-in search" => "内置搜索需要支持该能力的 Responses 部署",
                    "output token budget outside profile range" => "请检查输出 token 数与模型上限",
                    "reasoning and tools cannot be combined" => "此部署不能同时启用推理与工具调用",
                    "hosted search cannot be retried" => "使用内置搜索时请将重试次数设为零",
                    e if e.starts_with("unsupported effort") => "推理档位不在模型可用列表中",
                    _ => "模型能力与当前角色配置不兼容，请检查请求选项",
                };
                Error(StatusCode::BAD_REQUEST, hint)
            })
    }
}

async fn list(State(s): App) -> Json<Value> {
    Json(json!({"providers":s.providers.list()}))
}

async fn create(State(s): App, input: Input<Draft>) -> Reply {
    let Json(draft) = input.map_err(|_| invalid())?;
    let id = tokio::task::spawn_blocking(move || s.providers.save(draft))
        .await
        .map_err(|_| Error(StatusCode::INTERNAL_SERVER_ERROR, "保存模型配置失败"))??;
    Ok(Json(json!({"id":id})))
}

async fn key(State(s): App, Path(id): Path<String>, input: Input<Credential>) -> Reply {
    let Json(input) = input.map_err(|_| invalid())?;
    s.providers.replace_key(&id, input.key)?;
    Ok(Json(json!({"id":id})))
}

async fn test_draft(State(s): App, input: Input<Draft>) -> Reply {
    let Json(draft) = input.map_err(|_| invalid())?;
    s.providers.probe(draft).await
}

async fn test_saved(State(s): App, Path(id): Path<String>) -> Reply {
    s.providers.probe(s.providers.get(&id)?).await
}

impl Providers {
    async fn probe(&self, draft: Draft) -> Reply {
        let _permit = self.probes.try_acquire().map_err(|_| {
            Error(
                StatusCode::TOO_MANY_REQUESTS,
                "已有两个连接测试，请稍后再试",
            )
        })?;
        draft.validate(&self.base)?;
        let mut model = draft.model;
        // No persisted Responses thread, application instructions, history,
        // tool execution, retries or paid search in a connectivity test.
        model.continuation = false;
        let request = Request {
            prompt: "Reply with OK.".into(),
            options: Options {
                stream: draft.options.stream,
                effort: draft.options.effort,
                max_tokens: Some(draft.options.max_tokens.unwrap_or(512).min(512)),
                ..Options::default()
            },
            ..Request::default()
        };
        let client = Client::new(model, draft.key).map_err(|_| invalid())?;
        let start = Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(30),
            client.generate(&request, &mut |_| {}),
        )
        .await
        .map_err(|_| {
            Error(
                StatusCode::GATEWAY_TIMEOUT,
                "模型测试超过 30 秒，请检查端点或推理设置",
            )
        })?;
        match result {
            Ok(reply) if reply.calls.is_empty() && !reply.text.trim().is_empty() => Ok(Json(
                json!({"ok":true,"latency_ms":start.elapsed().as_millis()}),
            )),
            Ok(_) => Err(Error(StatusCode::BAD_GATEWAY, "模型未返回有效文本")),
            Err(e) => {
                let detail = e.to_string();
                let hint = if detail.contains("HTTP 401") || detail.contains("HTTP 403") {
                    "模型服务拒绝认证，请检查 API Key 和模型权限"
                } else if detail.contains("HTTP 402") {
                    "请检查模型账户余额"
                } else if detail.contains("HTTP 429") {
                    "模型服务限流，请稍后再试"
                } else if detail.contains("HTTP 404") {
                    "找不到模型或接口，请检查完整端点路径和模型名"
                } else if detail.contains("request to model service") {
                    "无法连接模型服务，请检查网络、地址和证书"
                } else {
                    "模型测试未收到完整回答，请检查协议、模型名、流式与推理设置"
                };
                Err(Error(StatusCode::BAD_GATEWAY, hint))
            }
        }
    }
}

#[cfg(test)]
mod tests;
