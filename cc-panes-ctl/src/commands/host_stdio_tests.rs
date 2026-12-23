use super::*;
use std::collections::BTreeMap;
use std::ffi::OsStr;

#[test]
fn command_keeps_arguments_separate_and_hides_the_spec() {
    let spec = HostStdioSpec {
        command: "ccpanes-no-such-program".to_string(),
        args: vec!["a b".to_string(), "say \"hi\"".to_string()],
        env: BTreeMap::from([("API_KEY".to_string(), "secret".to_string())]),
    };
    let command = build_command(&spec, None);
    assert_eq!(command.get_program(), "ccpanes-no-such-program");
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        ["a b", "say \"hi\""].map(OsStr::new)
    );
    let envs: BTreeMap<_, _> = command.get_envs().collect();
    assert_eq!(envs[OsStr::new("API_KEY")], Some(OsStr::new("secret")));
    // server 不该看到整份描述，也不该继承只为 interop 设的 WSLENV
    assert_eq!(envs[OsStr::new(SPEC_ENV)], None);
    assert_eq!(envs[OsStr::new("WSLENV")], None);
}

#[test]
fn unc_working_directory_falls_back_to_home() {
    let home = Some(PathBuf::from(r"C:\Users\me"));
    let cwd = |dir: &str| child_cwd(Some(PathBuf::from(dir)), home.clone());
    assert_eq!(cwd(r"\\wsl.localhost\Ubuntu\home\me\app"), home);
    assert_eq!(cwd(r"D:\app"), Some(PathBuf::from(r"D:\app")));
    assert_eq!(child_cwd(None, home.clone()), home);
}
