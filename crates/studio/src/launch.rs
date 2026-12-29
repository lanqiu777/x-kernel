//! Only the operator can grant a workspace. API callers select a name.
use crate::demo::Demo;
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, path::PathBuf};
use x_app::Application;

pub const USAGE: &str = "x-studio [--setup | --demo | --deepseek | PROFILE] [DIRECTORY] [PORT]
x-studio start [--setup | --deepseek | PROFILE] [DIRECTORY] [PORT]
x-studio status | open | stop [DIRECTORY]   (macOS/Linux, default ~/.x-kernel/studio)
  --workspace NAME=ROOT   grant an alternate root for the profile's file aliases (repeatable)
  --review-commands FILE  trusted fixed executable recipes for --review-root
  --review-root DIR       enable per-call operator approval for chat file tools (Unix)
  --session-tools         let root agents propose mail to their immediate leads/reports
  --setup                 configure models in Studio (default). No environment keys.
  --demo                  disposable offline team rehearsal
  --deepseek              use DEEPSEEK_API_KEY or X_KERNEL_API_KEY";

pub struct Launch {
    pub apps: BTreeMap<String, Application>,
    pub dir: PathBuf,
    pub port: u16,
    pub setup: bool,
    pub chat: bool,
    pub session_tools: bool,
    pub review_root: Option<PathBuf>,
    pub review_commands: Option<PathBuf>,
    pub _demo: Option<Demo>,
}

impl Launch {
    pub async fn parse(args: Vec<String>, background: bool) -> Result<Self> {
        let mut args = args.into_iter();
        let mut pos = Vec::new();
        let mut roots = BTreeMap::new();
        let mut session_tools = false;
        let mut review_root = None;
        let mut review_commands = None;
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--review-commands" => {
                    ensure!(
                        review_commands.is_none(),
                        "expected one review command file"
                    );
                    review_commands = Some(PathBuf::from(
                        args.next().context("expected --review-commands FILE")?,
                    ));
                }
                "--review-root" => {
                    ensure!(
                        cfg!(unix) && review_root.is_none(),
                        "--review-root requires Unix and a single directory"
                    );
                    review_root = Some(PathBuf::from(
                        args.next().context("expected --review-root DIR")?,
                    ));
                }
                "--session-tools" => session_tools = true,
                "--workspace" => {
                    let pair = args.next().context("expected --workspace NAME=ROOT")?;
                    let (name, path) = pair
                        .split_once('=')
                        .context("expected --workspace NAME=ROOT")?;
                    ensure!(
                        !path.is_empty()
                            && name != "default"
                            && (1..=48).contains(&name.len())
                            && name
                                .chars()
                                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')),
                        "invalid workspace name or path"
                    );
                    ensure!(
                        roots.insert(name.to_owned(), PathBuf::from(path)).is_none(),
                        "duplicate workspace {name}"
                    );
                }
                _ => pos.push(arg),
            }
        }
        ensure!(pos.len() <= 3, "{USAGE}");
        let mode = pos.first().map(String::as_str).unwrap_or("--setup");
        let setup = mode == "--setup";
        ensure!(
            review_root.is_none() || setup || mode == "--deepseek",
            "--review-root requires --setup or --deepseek"
        );
        ensure!(
            review_commands.is_none() || review_root.is_some(),
            "--review-commands requires --review-root"
        );
        let mut dir = match pos.get(1) {
            Some(path) => PathBuf::from(path),
            None if setup || background => default_dir()?,
            None => PathBuf::from(".runs/studio"),
        };
        let port = pos
            .get(2)
            .map(|s| s.parse())
            .transpose()
            .context("invalid port")?
            .unwrap_or(0);
        let mut demo = None;
        let app = match mode {
            "--demo" => {
                ensure!(pos.len() == 1 && roots.is_empty(), "{USAGE}");
                let (temp, config) = Demo::open().await?;
                dir = temp.0.clone();
                demo = Some(temp);
                eprintln!("临时团队演示，正常退出时删除本次数据。");
                Application::new(config)?.with_keys(String::new(), String::new())
            }
            "--setup" => {
                // No route can execute this placeholder. A named recipe is mandatory.
                let config = serde_json::from_value(serde_json::json!({
                    "model":{"protocol":"chat","endpoint":"http://127.0.0.1:0","model":"请选择模型"},
                    "instructions":"Answer the user's request in their language."
                }))?;
                Application::new(config)?.with_keys(String::new(), String::new())
            }
            "--deepseek" => {
                let mut config: x_app::Config =
                    serde_json::from_str(include_str!("../../../profiles/deepseek.json"))?;
                config.options.stream = true;
                let key = std::env::var("DEEPSEEK_API_KEY")
                    .or_else(|_| std::env::var("X_KERNEL_API_KEY"))
                    .context("set DEEPSEEK_API_KEY or use --setup")?;
                ensure!(!key.trim().is_empty(), "empty DEEPSEEK_API_KEY");
                Application::new(config)?.with_keys(key, String::new())
            }
            path => {
                ensure!(!path.starts_with('-'), "{USAGE}");
                Application::from_file(path).await?
            }
        };
        let mut apps = BTreeMap::new();
        for (name, path) in roots {
            let recipe = app
                .with_workspace(&path)
                .await
                .with_context(|| format!("workspace {name} ({})", path.display()))?;
            apps.insert(name, recipe);
        }
        apps.insert("default".into(), app);
        Ok(Self {
            dir,
            port,
            apps,
            session_tools,
            review_root,
            review_commands,
            setup,
            chat: setup || mode == "--deepseek",
            _demo: demo,
        })
    }
}

pub fn default_dir() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("HOME").context("set HOME or supply a data directory")?)
            .join(".x-kernel/studio"),
    )
}
