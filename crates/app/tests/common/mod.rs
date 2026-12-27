use anyhow::Result;
use std::path::PathBuf;

pub struct Temp(pub PathBuf);
impl Temp {
    pub fn new(name: &str) -> Result<Self> {
        let path = std::env::temp_dir().join(format!("x-app-{name}-{}", std::process::id()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
