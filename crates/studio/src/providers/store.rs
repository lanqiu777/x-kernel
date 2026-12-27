//! Each preset is immutable. A checkpoint references an ID, never a mutable
//! "current model". Only Preset can cross the persistence boundary.
use super::{Draft, Error, Result};
use anyhow::{Context, ensure};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};
use tokio::sync::Semaphore;
use x_app::Application;
use x_model::{Options, Profile};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preset {
    name: String,
    model: Profile,
    options: Options,
    requires_key: bool,
}

// No Serialize, Deserialize or Debug implementation for live credentials.
struct Entry {
    preset: Preset,
    key: String,
}

impl Entry {
    fn ready(&self) -> bool {
        !self.preset.requires_key || !self.key.is_empty()
    }

    fn draft(&self) -> Result<Draft> {
        if !self.ready() {
            return Err(Error(
                StatusCode::CONFLICT,
                "请在模型设置中重新输入此配置的 API Key",
            ));
        }
        Ok(Draft {
            name: self.preset.name.clone(),
            model: self.preset.model.clone(),
            options: self.preset.options.clone(),
            key: self.key.clone(),
        })
    }
}

type Entries = BTreeMap<String, Entry>;

pub struct Providers {
    path: PathBuf,
    entries: Mutex<Entries>,
    writer: Mutex<()>,
    pub(super) base: Application,
    pub(super) probes: Semaphore,
}

impl Providers {
    pub fn open(dir: &Path, app: &Application) -> anyhow::Result<Self> {
        let path = dir.join("providers");
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&path)
            .context("cannot create model settings directory")?;
        ensure!(
            path.symlink_metadata()?.is_dir(),
            "invalid model settings directory"
        );
        let mut entries = Entries::new();
        for item in fs::read_dir(&path)? {
            let item = item?;
            let filename = item.file_name();
            let Some(id) = filename
                .to_str()
                .and_then(|f| f.strip_suffix(".json"))
                .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            else {
                continue;
            };
            if !item.file_type()?.is_file() {
                continue;
            }
            // A corrupt entry must not prevent unrelated sessions from opening.
            // Never silently replace a missing ID with the startup endpoint.
            match fs::read(item.path())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Preset>(&bytes).ok())
                .filter(|preset| super::valid_url(&preset.model.endpoint))
            {
                Some(preset) => {
                    entries.insert(
                        id.to_owned(),
                        Entry {
                            preset,
                            key: String::new(),
                        },
                    );
                }
                None => eprintln!("skipping invalid model preset {id}"),
            }
        }
        Ok(Self {
            path,
            base: app.clone(),
            entries: Mutex::new(entries),
            writer: Mutex::new(()),
            probes: Semaphore::new(2),
        })
    }

    fn entries(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().expect("model catalog mutex poisoned")
    }

    pub fn model(&self, id: &str) -> Option<String> {
        if id == "default" {
            return Some(self.base.config().model.model.clone());
        }
        self.entries()
            .get(id)
            .map(|entry| entry.preset.model.model.clone())
    }

    pub fn apply(&self, app: &Application, id: Option<&str>) -> Result<Application> {
        match id {
            Some("default") | None => Ok(app.clone()),
            Some(id) => self.get(id)?.apply(app),
        }
    }

    pub(super) fn get(&self, id: &str) -> Result<Draft> {
        self.entries().get(id).ok_or_else(missing)?.draft()
    }

    pub(super) fn list(&self) -> Vec<Value> {
        let entries = self.entries();
        let mut rows: Vec<_> = entries.iter().collect();
        rows.sort_by_key(|(_, entry)| &entry.preset.name);
        rows.into_iter()
            .map(|(id, entry)| {
                let mut row = json!(entry.preset);
                row["id"] = json!(id);
                row["ready"] = json!(entry.ready());
                row
            })
            .collect()
    }

    pub(super) fn replace_key(&self, id: &str, key: String) -> Result<()> {
        let mut entries = self.entries();
        let entry = entries.get_mut(id).ok_or_else(missing)?;
        if !entry.preset.requires_key {
            return Err(Error(StatusCode::CONFLICT, "此配置未启用密钥，请新建配置"));
        }
        super::validate_key(&key, &entry.preset)?;
        entry.key = key;
        Ok(())
    }

    // Called from a blocking task. Keep duplicate detection and publishing
    // under one lock, and never expose a partially written preset to readers.
    pub(super) fn save(&self, draft: Draft) -> Result<String> {
        draft.validate(&self.base)?;
        let name = draft.name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 80 || name.contains(char::is_control) {
            return Err(Error(
                StatusCode::BAD_REQUEST,
                "配置名称需要 1 到 80 个可见字符",
            ));
        }
        let preset = Preset {
            name,
            model: draft.model,
            options: draft.options,
            requires_key: !draft.key.is_empty(),
        };
        let _writer = self.writer.lock().expect("model writer mutex poisoned");
        if self
            .entries()
            .values()
            .any(|entry| entry.preset.name == preset.name)
        {
            return Err(Error(StatusCode::CONFLICT, "配置名称已存在，请更换名称"));
        }
        let id = crate::random_hex::<16>()?;
        write_preset(&self.path, &id, &preset).map_err(|_| {
            Error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "无法保存模型配置，请检查数据目录权限和磁盘空间",
            )
        })?;
        self.entries().insert(
            id.clone(),
            Entry {
                preset,
                key: draft.key,
            },
        );
        Ok(id)
    }
}

fn missing() -> Error {
    Error(StatusCode::NOT_FOUND, "找不到会话绑定的模型配置")
}

fn write_preset(dir: &Path, id: &str, preset: &Preset) -> anyhow::Result<()> {
    let tmp = dir.join(format!(".{id}.tmp"));
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    let result = (|| {
        file.write_all(&serde_json::to_vec_pretty(preset)?)?;
        file.sync_all()?;
        fs::hard_link(&tmp, dir.join(format!("{id}.json")))?;
        Ok(())
    })();
    let _ = fs::remove_file(tmp);
    result
}
