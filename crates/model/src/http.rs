use crate::{Decoder, Model, Profile, Protocol, Reply, Request, Update};
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::{Client as Http, Url};
use std::time::Duration;

/// Provider refusal without its body, credentials or endpoint.
#[derive(Debug)]
pub(crate) struct Refusal(pub reqwest::StatusCode);

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "model endpoint HTTP {}", self.0)
    }
}
impl std::error::Error for Refusal {}

/// Cloneable transport bound to one deployment. Clones share the connection
/// pool. The API key remains private and is never serialized.
#[derive(Clone)]
pub struct Client {
    http: Http,
    profile: Profile,
    key: String,
}
impl Client {
    /// Deployment in use, excluding transport credentials.
    pub fn profile(&self) -> &Profile {
        &self.profile
    }
    pub(crate) fn with_profile(&self, profile: Profile) -> Self {
        Self {
            profile,
            ..self.clone()
        }
    }
    /// Endpoint is a full URL. Gemini templates may use {model} and {method}.
    pub fn new(profile: Profile, key: String) -> Result<Self> {
        let http = Http::builder()
            .timeout(Duration::from_secs(120))
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { http, profile, key })
    }
}
#[async_trait]
impl Model for Client {
    fn deployment(&self) -> Option<&Profile> {
        Some(self.profile())
    }

    async fn generate(&self, r: &Request, emit: &mut (dyn FnMut(Update) + Send)) -> Result<Reply> {
        self.generate_observed(r, emit, &mut || {}).await
    }
    async fn generate_observed(
        &self,
        r: &Request,
        emit: &mut (dyn FnMut(Update) + Send),
        chunk_ready: &mut (dyn FnMut() + Send),
    ) -> Result<Reply> {
        let p = &self.profile;
        let body = p.compile(r)?;
        let method = if r.options.stream {
            "streamGenerateContent"
        } else {
            "generateContent"
        };
        let mut url = Url::parse(
            &p.endpoint
                .replace("{model}", &p.model)
                .replace("{method}", method),
        )?;
        ensure!(
            url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))),
            "https required outside loopback"
        );
        if p.protocol == Protocol::Gemini && r.options.stream {
            url.query_pairs_mut().append_pair("alt", "sse");
        }
        // Paths and query parameters may contain sensitive deployment identifiers.
        let origin = url.origin().ascii_serialization();
        let request = self.http.post(url).json(&body);
        let request = match p.protocol {
            Protocol::Messages => request
                .header("x-api-key", &self.key)
                .header("anthropic-version", "2023-06-01"),
            Protocol::Gemini => request.header("x-goog-api-key", &self.key),
            _ if !self.key.is_empty() => request.bearer_auth(&self.key),
            _ => request,
        };
        // Only retry explicit refusal before any bytes have been consumed.
        // A timeout or disconnect can follow successful server processing.
        let mut attempt = 0;
        let response = loop {
            let response = request
                .try_clone()
                .context("model request is not buffered")?
                .send()
                .await
                .map_err(|e| e.without_url())
                .with_context(|| format!("request to model service {origin} failed"))?;
            if r.options.search
                || attempt >= r.options.retries
                || !matches!(response.status().as_u16(), 429 | 503)
            {
                break response;
            }
            let delay = match response.headers().get(reqwest::header::RETRY_AFTER) {
                None => Duration::from_millis(250 << attempt),
                Some(value) => {
                    let Some(seconds) = value
                        .to_str()
                        .ok()
                        .and_then(|v| v.parse::<u64>().ok())
                        .filter(|s| *s <= 10)
                    else {
                        break response;
                    };
                    Duration::from_secs(seconds)
                }
            };
            drop(response);
            attempt += 1;
            tokio::time::sleep(delay).await;
        };
        ensure!(response.status().is_success(), Refusal(response.status()));
        let mut total = 0;
        let mut stream = response.bytes_stream();
        let mut decoder = Decoder::for_request(p, &r.options)?;
        let mut data = vec![];
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| e.without_url())?;
            total += bytes.len();
            ensure!(total <= 16 * 1024 * 1024, "model response too large");
            if r.options.stream {
                decoder.push_observed(&bytes, emit, chunk_ready)?;
            } else {
                data.extend_from_slice(&bytes);
            }
        }
        let reply = if r.options.stream {
            decoder.finish_with(emit)?
        } else {
            p.protocol.parse(serde_json::from_slice(&data)?)?
        };
        let mut reply = p.bind(reply)?;
        if r.options.output.is_some() && reply.calls.is_empty() {
            ensure!(
                serde_json::from_str::<serde_json::Value>(&reply.text).is_ok_and(|v| v.is_object()),
                "structured response is not a JSON object"
            );
        }
        if !r.options.stream {
            crate::reasoning::Display::new(p, &r.options).finish(&mut reply, emit);
            emit(Update::Text(reply.text.clone()));
        }
        emit(Update::Complete);
        Ok(reply)
    }
}
