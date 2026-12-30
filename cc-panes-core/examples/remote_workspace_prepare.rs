//! 对真实 SSH 主机准备远程工作空间占位目录（docs/126），打印本机路径。
//! `cargo run -p cc-panes-core --example remote_workspace_prepare -- <data_dir> <machine_id> <remote_path>`
use std::path::Path;
use std::sync::Arc;

use cc_panes_core::services::{remote_workspace, SshCredentialService, SshMachineService};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [data_dir, machine_id, path] = args.as_slice() else {
        anyhow::bail!("usage: <data_dir> <machine_id> <remote_path>");
    };
    let data_dir = Path::new(data_dir);
    let machines = SshMachineService::new(
        data_dir.join("ssh-machines.json"),
        Arc::new(SshCredentialService::default()),
    );
    let machine = machines
        .get(machine_id)
        .ok_or_else(|| anyhow::anyhow!("machine {machine_id} not found"))?;
    let dir = remote_workspace::prepare(data_dir, machines.connection_service(), &machine, path)?;
    println!("{}", dir.display());
    Ok(())
}
