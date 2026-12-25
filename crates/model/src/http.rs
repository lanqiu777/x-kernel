use crate::{Decoder, Model, Profile, Protocol, Reply, Request, Update};
use anyhow::{Result, ensure};
use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::{Client as Http, Url};
use std::time::Duration;

#[derive(Clone)]
pub struct Client {
    http: Http,
    profile: Profile,
    key: String,
}
impl Client {
    pub fn profile(&self) -> &Profile {
        &self.profile
    }
    /// Endpoint is a full URL. Gemini templates may use {model} and {method}.
    pub fn new(profile: Profile, key: String) -> Result<Self> {
        let http = Http::builder()
            .timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { http, profile, key })
    }
}
#[async_trait]
impl Model for Client {
    async fn generate(&self, r: &Request, emit: &mut (dyn FnMut(Update) + Send)) -> Result<Reply> {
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
        let request = self.http.post(url).json(&body);
        let request = match p.protocol {
            Protocol::Messages => request
                .header("x-api-key", &self.key)
                .header("anthropic-version", "2023-06-01"),
            Protocol::Gemini => request.header("x-goog-api-key", &self.key),
            _ if !self.key.is_empty() => request.bearer_auth(&self.key),
            _ => request,
        };
        let response = request.send().await.map_err(|e| e.without_url())?;
        ensure!(
            response.status().is_success(),
            "model endpoint HTTP {}",
            response.status()
        );
        let mut total = 0;
        let mut stream = response.bytes_stream();
        let mut decoder = Decoder::new(p.protocol);
        let mut data = vec![];
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| e.without_url())?;
            total += bytes.len();
            ensure!(total <= 16 * 1024 * 1024, "model response too large");
            if r.options.stream {
                decoder.push(&bytes, emit)?;
            } else {
                data.extend_from_slice(&bytes);
            }
        }
        let mut reply = if r.options.stream {
            decoder.push(b"\n\n", emit)?;
            decoder.finish()?
        } else {
            let reply = p.protocol.parse(serde_json::from_slice(&data)?)?;
            emit(Update::Text(reply.text.clone()));
            reply
        };
        reply.origin = Some((p.endpoint.clone(), p.model.clone()));
        emit(Update::Complete);
        Ok(reply)
    }
}
