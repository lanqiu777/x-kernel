//! Discovery is a separate, explicitly authorized operation from the one-call
//! connection test. A saved key is always tied to its original destination.
use super::{App, Draft, Error, Input, Providers, Reply, invalid};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Deserialize;
use serde_json::json;
use x_model::Client;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Preview {
    confirm: bool,
    draft: Draft,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Saved {
    confirm: bool,
}

pub(super) async fn draft(State(s): App, input: Input<Preview>) -> Reply {
    let Json(preview) = input.map_err(|_| Error::invalid())?;
    s.providers.discover(preview.confirm, preview.draft).await
}

pub(super) async fn saved(State(s): App, Path(id): Path<String>, input: Input<Saved>) -> Reply {
    let Json(saved) = input.map_err(|_| Error::invalid())?;
    s.providers
        .discover(saved.confirm, s.providers.get(&id)?)
        .await
}

impl Providers {
    async fn discover(&self, confirm: bool, draft: Draft) -> Reply {
        if !confirm {
            return Err(Error(
                StatusCode::BAD_REQUEST,
                "请确认探测将发送多次请求并可能计费",
            ));
        }
        // Deployment checks precede team negotiation. A team which requires
        // tools should still be able to inspect a draft with tools unmarked.
        draft.validate_target()?;
        let _permit = self.probes.try_acquire().map_err(|_| {
            Error(
                StatusCode::TOO_MANY_REQUESTS,
                "已有两个测试正在运行，请稍后再试",
            )
        })?;
        let client = Client::new(draft.model, draft.key).map_err(|_| invalid())?;
        Ok(Json(json!(client.discover(&draft.options).await)))
    }
}
