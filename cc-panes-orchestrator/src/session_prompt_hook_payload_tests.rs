use super::{prompt_from_hook_turn, HookInfo};

fn turn(prompt: impl Into<String>) -> HookInfo {
    HookInfo {
        prompt: Some(prompt.into()),
        ..Default::default()
    }
}

#[test]
fn takes_trimmed_prompt_and_skips_noise() {
    assert_eq!(
        prompt_from_hook_turn(&turn("  把登录页改成扫码  ")).as_deref(),
        Some("把登录页改成扫码")
    );
    assert_eq!(prompt_from_hook_turn(&turn("   ")), None);
    assert_eq!(prompt_from_hook_turn(&turn("hi")), None);
    assert_eq!(prompt_from_hook_turn(&HookInfo::default()), None);
    let long = "字".repeat(300);
    let got = prompt_from_hook_turn(&turn(long)).unwrap();
    assert_eq!(got.chars().count(), 200);
}
