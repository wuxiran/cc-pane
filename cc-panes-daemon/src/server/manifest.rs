//! daemon 访问令牌与 manifest 文件的读写。

use super::*;

const MANIFEST_FILE: &str = "daemon-manifest.json";

pub fn generate_token() -> String {
    let mut bytes = [0_u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn write_manifest(runtime_dir: &FsPath, config: &DaemonConfig) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(runtime_dir)?;
    let path = runtime_dir.join(MANIFEST_FILE);
    let manifest = DaemonManifest {
        addr: config.addr().to_string(),
        token: config.token().to_string(),
        pid: std::process::id(),
        started_at: config.inner.started_at,
    };
    let data = serde_json::to_vec_pretty(&manifest)?;
    atomic_file::write_atomic(&path, data)?;
    Ok(path)
}

pub fn read_manifest(runtime_dir: &FsPath) -> Option<DaemonManifest> {
    let content = std::fs::read(runtime_dir.join(MANIFEST_FILE)).ok()?;
    serde_json::from_slice(&content).ok()
}
