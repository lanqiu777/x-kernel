//! Trusted, statically linked session extensions. A factory is evaluated
//! once per active session. Cloning an application shares the factory, never
//! an installation. Configuration cannot name a shared library or run code.
//!
//! ```
//! use x_app::sdk::{Application, Result, ToolPlugin, Spec};
//! use serde::Deserialize;
//! use serde_json::json;
//! #[derive(Deserialize)]
//! #[serde(deny_unknown_fields)]
//! struct Input { text: String }
//!
//! fn install(app: Application) -> Application {
//!     app.with_plugin(|| {
//!         Ok(ToolPlugin::new("editor").root_handler(
//!             Spec {
//!                 name: "characters".into(),
//!                 description: "Count Unicode scalar values.".into(),
//!                 schema: json!({"type":"object","required":["text"],
//!                     "properties":{"text":{"type":"string"}},"additionalProperties":false}),
//!             },
//!             |args: Input| async move { Ok(args.text.chars().count()) },
//!         ))
//!     })
//! }
//! ```
//!
//! Add `characters` to the profile's `allow` list to expose it. For
//! services, driver hooks or custom cleanup implement [Plugin] directly.
pub use crate::{Application, DriverHooks, Operation, Session, StreamEvent};
pub use x_kernel::{Catalog, Context, Event, Hook, Manifest, Plugin, Result, Scope, async_trait};
pub use x_tools::{Completed, Invocation, Registry, Spec, Tool};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{future::Future, pin::Pin, sync::Arc};

pub(crate) type Factory = Arc<dyn Fn() -> Result<Box<dyn Plugin>> + Send + Sync>;

impl Application {
    /// Add a trusted plugin factory. Defer resource acquisition until install.
    /// Duplicate names, undeclared services and failed installations trigger
    /// normal kernel rollback. Reuse the same factories when resuming.
    #[must_use]
    pub fn with_plugin<P: Plugin + 'static>(
        mut self,
        f: impl Fn() -> Result<P> + Send + Sync + 'static,
    ) -> Self {
        self.extensions.push(Arc::new(move || Ok(Box::new(f()?))));
        self
    }
}

type Response = Pin<Box<dyn Future<Output = Result<Value>> + Send>>;

struct Function {
    root: bool,
    run: Box<dyn Fn(Value) -> Response + Send + Sync>,
}
#[async_trait]
impl Tool for Function {
    fn root_only(&self) -> bool {
        self.root
    }
    async fn call(&self, args: Value) -> Result<Value> {
        (self.run)(args).await
    }
}

/// A group of typed asynchronous handlers installed into the session registry.
/// The registry checks the grant, input schema and guards before deserialization.
#[must_use]
pub struct ToolPlugin {
    name: String,
    tools: Vec<(Spec, Arc<dyn Tool>)>,
}

impl ToolPlugin {
    /// Create an extension with a unique plugin name and no grants.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            tools: vec![],
        }
    }

    /// Register an implementation that manages its own deadline or role policy.
    pub fn tool(mut self, spec: Spec, tool: impl Tool + 'static) -> Self {
        self.tools.push((spec, Arc::new(tool)));
        self
    }

    /// Declare a typed handler for members authorized by the profile.
    pub fn handler<I, O, F, Fut>(self, spec: Spec, f: F) -> Self
    where
        I: DeserializeOwned + Send + 'static,
        O: Serialize + 'static,
        F: Fn(I) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<O>> + Send + 'static,
    {
        self.add(spec, false, f)
    }

    /// Declare a typed handler hidden from worker requests even when inherited.
    pub fn root_handler<I, O, F, Fut>(self, spec: Spec, f: F) -> Self
    where
        I: DeserializeOwned + Send + 'static,
        O: Serialize + 'static,
        F: Fn(I) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<O>> + Send + 'static,
    {
        self.add(spec, true, f)
    }

    fn add<I, O, F, Fut>(self, spec: Spec, root: bool, f: F) -> Self
    where
        I: DeserializeOwned + Send + 'static,
        O: Serialize + 'static,
        F: Fn(I) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<O>> + Send + 'static,
    {
        let f = Arc::new(f);
        self.tool(
            spec,
            Function {
                root,
                run: Box::new(move |args| {
                    let f = f.clone();
                    Box::pin(async move {
                        let output = f(serde_json::from_value(args)?).await?;
                        Ok(serde_json::to_value(output)?)
                    })
                }),
            },
        )
    }
}

#[async_trait]
impl Plugin for ToolPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(&self.name).requires::<Registry>()
    }
    async fn install(&self, ctx: &mut Context<'_>) -> Result<()> {
        let registry = ctx.require::<Registry>()?;
        for (spec, tool) in &self.tools {
            registry.register(ctx.scope(), spec.clone(), tool.clone())?;
        }
        Ok(())
    }
}
