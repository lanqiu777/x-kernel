//! Select grants before opening a writer. A model capability is not an
//! authorization. Only the two plain chat launchers permit built-in recipes.
use super::Studio;
use crate::{
    api::{ApiResult, Error},
    office::Binding,
};
use axum::http::StatusCode;
use x_app::Application;

pub struct Selection {
    pub workspace: String,
    pub provider: String,
    pub mode: String,
}

impl Studio {
    pub fn tool_modes(&self) -> &'static [&'static str] {
        #[cfg(unix)]
        if self.chat && self.reviews.is_some() {
            return &["auto", "basic", "team", "review", "off"];
        }
        if self.chat {
            &["auto", "basic", "team", "off"]
        } else {
            &["profile"]
        }
    }

    pub fn profile_tools(&self) -> Vec<String> {
        let mut names = self.apps["default"].config().root_tool_names();
        if self.session_tools {
            names.extend(["session_contacts".into(), "session_send".into()]);
        }
        names
    }

    pub(super) async fn resolve(
        &self,
        id: &str,
        selection: Option<Selection>,
        saved: Option<&Binding>,
    ) -> ApiResult<(Application, Binding, bool)> {
        let Selection {
            workspace,
            provider,
            mode,
        } = match (selection, saved) {
            (Some(choice), None) if self.tool_modes().contains(&choice.mode.as_str()) => choice,
            // Legacy databases use "profile" to retain the original grants.
            (None, Some(b)) => Selection {
                workspace: b.workspace.clone(),
                provider: b.provider.clone(),
                mode: b.tool_mode.clone(),
            },
            _ => {
                return Err(Error(
                    StatusCode::BAD_REQUEST,
                    "工具模式不适用于当前启动配置",
                ));
            }
        };
        if self.setup && provider == "default" {
            return Err(Error(
                StatusCode::BAD_REQUEST,
                "请先在模型设置中添加并选择模型",
            ));
        }
        let base = self.apps.get(&workspace).ok_or(Error(
            StatusCode::BAD_REQUEST,
            "找不到工作区，请检查启动参数 --workspace",
        ))?;
        let mut app = self.providers.apply(base, Some(&provider))?;
        let cfg = app.config();
        let supported = cfg.model.tools
            && !(cfg.model.compat.disable_reasoning_tools
                && cfg.options.effort.as_deref().is_some_and(|v| v != "none"));
        let mode = match mode.as_str() {
            "auto" if self.chat => {
                if supported {
                    "basic"
                } else {
                    "off"
                }
            }
            "profile" => "profile",
            #[cfg(unix)]
            "review" if self.chat && self.reviews.is_some() => "review",
            "basic" | "team" | "off" if self.chat => mode.as_str(),
            _ => return Err(Error(StatusCode::CONFLICT, "请使用原工具配置启动会话")),
        };
        let bridge = self.session_tools && mode != "off";
        if (bridge || matches!(mode, "basic" | "team" | "review")) && !supported {
            return Err(Error(
                StatusCode::BAD_REQUEST,
                "当前模型或推理设置不支持工具，请修改模型配置",
            ));
        }
        if matches!(mode, "basic" | "team" | "review") {
            app = app
                .with_chat_tools(mode == "team")
                .map_err(|_| Error(StatusCode::BAD_REQUEST, "模型配置与工具模式不兼容"))?;
        } else if mode == "off" {
            app = app.without_hosted_search()?;
        }
        if mode == "review" {
            app = app.with_review_timeout();
        }
        let mut expected = Binding::new(&app, workspace, provider)?;
        expected.tool_mode = mode.into();
        #[cfg(unix)]
        if mode == "review" {
            expected.bind_review_root(
                self.reviews
                    .as_ref()
                    .ok_or_else(Error::invalid)?
                    .fingerprint(),
            );
        }
        let binding = self.office.bind(id, &expected).await?;
        if binding != expected {
            return Err(Error(
                StatusCode::CONFLICT,
                "会话绑定的模型、工具或工作目录已变化，请用原配置启动或新建会话",
            ));
        }
        Ok((app, binding, bridge))
    }
}
