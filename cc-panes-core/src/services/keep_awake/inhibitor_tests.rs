use super::*;

fn assertions() -> String {
    let output = std::process::Command::new("pmset")
        .args(["-g", "assertions"])
        .output()
        .expect("pmset");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// 真机验证：会真的创建一个系统电源断言。`cargo test -- --ignored` 手动跑。
#[test]
#[ignore]
fn real_assertion_is_visible_to_pmset_and_released_on_drop() {
    let reason = "CC-Panes keep-awake self-test";
    let hold = system_inhibitor().acquire(reason).expect("acquire");
    assert!(assertions().contains(reason));
    drop(hold);
    assert!(!assertions().contains(reason));
}
