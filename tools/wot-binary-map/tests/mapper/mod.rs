use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};
use wot_screenplay::Actor;

static NEXT: AtomicU64 = AtomicU64::new(0);

pub struct MappingWorkspace(PathBuf);

pub fn analyst() -> Actor<MappingWorkspace> {
    let path = std::env::temp_dir().join(format!(
        "wg-map-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&path).unwrap();
    Actor::named("Binary analyst").who_can(MappingWorkspace(path))
}

impl Drop for MappingWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl MappingWorkspace {
    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    pub fn map(&mut self, input: &Path, destination: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_wg-binary-map"))
            .arg(input)
            .arg("--output")
            .arg(self.path(destination))
            .output()
            .unwrap()
    }

    pub fn artifact(&self, destination: &str, file: &str) -> Vec<u8> {
        fs::read(self.path(destination).join(file)).unwrap()
    }

    pub fn report(&self, destination: &str) -> Value {
        serde_json::from_slice(&self.artifact(destination, "mapping.json")).unwrap()
    }

    pub fn compile(&mut self, destination: &str) -> Output {
        Command::new("rustc")
            .args(["--edition=2024", "--crate-type=lib"])
            .arg(self.path(destination).join("structures.rs"))
            .arg("--out-dir")
            .arg(&self.0)
            .output()
            .unwrap()
    }
}

pub fn assert_success(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
