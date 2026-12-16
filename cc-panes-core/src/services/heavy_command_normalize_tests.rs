use super::*;

#[test]
fn credentials_never_survive_either_ledger_field() {
    for command in [
        "export API_KEY=synthetic-secret-123",
        "set DATABASE_PASSWORD=synthetic-secret-123",
        "setx TOKEN \"synthetic secret value\"",
        "$env:API_KEY = 'synthetic secret value'",
        "mysql --password=\"synthetic secret value\" -e select",
        "mysql --password 'synthetic secret value'",
        "arbitrary-tool synthetic-secret-123",
    ] {
        assert!(
            !normalize(command).contains("synthetic"),
            "aggregate: {command}"
        );
        if !command.starts_with("arbitrary-tool") {
            assert!(!redact(command).contains("synthetic"), "display: {command}");
        }
    }
}

#[test]
fn normalize_table() {
    let cases = [
        ("cargo test -p cc-panes-core", "cargo test"),
        ("cd D:/repo && cargo build --release", "cargo build"),
        ("cd /x; cd /y && npm run build", "npm run build"),
        ("rg foo src", "rg"),
        ("grep -rn pattern .", "grep"),
        ("/usr/bin/cargo clippy --all", "cargo clippy"),
        (r"C:\Users\me\.cargo\bin\cargo.exe check", "cargo check"),
        ("RUST_LOG=debug cargo run", "cargo run"),
        ("npx vitest run web/test", "vitest"),
        ("pnpm exec tsc --noEmit", "pnpm exec tsc"),
        ("npm test", "npm test"),
        ("git status --short", "git status"),
        ("python script.py", "python"),
        ("make -j8", "make"),
        ("docker compose up -d", "docker compose"),
        ("cargo test 2>&1 | tail -n 20", "cargo test"),
        ("", "(empty)"),
        ("cd /only", "cd"),
    ];
    for (input, expected) in cases {
        assert_eq!(normalize(input), expected, "input: {input:?}");
    }
}

#[test]
fn redact_table() {
    let cases = [
        (
            "curl -H token=abc123 https://x",
            "curl -H token=*** https://x",
        ),
        ("API_KEY=sk-live-123456 cargo run", "API_KEY=*** cargo run"),
        ("--password=hunter2 ls", "--password=*** ls"),
        ("Authorization:Bearer-xyz ls", "Authorization:*** ls"),
        (
            "git clone https://user:pass@github.com/x/y.git",
            "git clone https://***@github.com/x/y.git",
        ),
        (
            "echo 0123456789abcdef0123456789abcdef0123456789abcdef",
            "echo ***",
        ),
        (
            "echo dGhpcyBpcyBhIHZlcnkgbG9uZyBiYXNlNjQgc3RyaW5nMTIz==",
            "echo ***",
        ),
        // 长但没有数字的词不是凭据（比如一个长标识符）
        (
            "cargo test nested_session_roots_use_nearest_owner_independent_of_input_order",
            "cargo test nested_session_roots_use_nearest_owner_independent_of_input_order",
        ),
        ("cargo build --release", "cargo build --release"),
        ("rg  foo   src", "rg foo src"),
        ("secret", "secret"),
        ("--key=", "--key="),
        ("COOKIE=a=b ls", "COOKIE=*** ls"),
        ("ls token", "ls token"),
        ("x=1 y=2 z=3", "x=1 y=2 z=3"),
        // 带路径分隔符的长文件名不是凭据（允许 `.` 之后的回归守卫）
        (
            "cat docs/107-performance-plan-0.12.22-with-a-long-name.md",
            "cat docs/107-performance-plan-0.12.22-with-a-long-name.md",
        ),
        (
            "rg foo --glob=!node_modules/**/dist-2024-01-01-build-output-x",
            "rg foo --glob=!node_modules/**/dist-2024-01-01-build-output-x",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(redact(input), expected, "input: {input:?}");
    }
}

/// 敏感 flag 后面单独一个值 token 的形态（审查发现 #6）。
#[test]
fn redact_masks_separate_value_tokens() {
    let cases = [
        ("mysql --password hunter2 -e x", "mysql --password *** -e x"),
        (
            "cargo run -- --token abc --other ok",
            "cargo run -- --token *** --other ok",
        ),
        ("foo --api-key sk-123 bar", "foo --api-key *** bar"),
        ("foo --secret-file path.txt", "foo --secret-file ***"),
        // 值紧跟 `=` 的 glued 形态不影响下一个 token
        ("foo --token=abc next", "foo --token=*** next"),
        // `-p` 只对密码类命令生效；cargo 的 -p 是包名
        ("mysql -p hunter2 db", "mysql -p *** db"),
        ("mysql -phunter2 db", "mysql -p*** db"),
        ("7z x -pS3cret a.7z", "7z x -p*** a.7z"),
        ("cargo test -p cc-panes-core", "cargo test -p cc-panes-core"),
        ("cargo test -pcc-panes-core", "cargo test -pcc-panes-core"),
        ("sudo mysql -pxyz", "sudo mysql -p***"),
        // 敏感 flag 后面已经是另一个 flag：没有值，不吞
        ("--password --other", "--password --other"),
        ("mysql -p -e x", "mysql -p -e x"),
    ];
    for (input, expected) in cases {
        assert_eq!(redact(input), expected, "input: {input:?}");
    }
}

/// `-H "Authorization: Bearer x"` / `Basic x`：掩 `Bearer` 之后那个。
#[test]
fn redact_masks_authorization_header_values() {
    let cases = [
        (
            r#"curl -H "Authorization: Bearer abc.def" https://x"#,
            r#"curl -H "Authorization: Bearer ***" https://x"#,
        ),
        (
            "curl -H 'Authorization: Basic dXNlcjpwYXNz' https://x",
            "curl -H 'Authorization: Basic ***' https://x",
        ),
        (
            "curl -H Authorization:Bearer-xyz",
            "curl -H Authorization:***",
        ),
        // 没有 Bearer 的裸头值
        (
            r#"curl -H "X-Api-Key: abc123" https://x"#,
            r#"curl -H "X-Api-Key: ***" https://x"#,
        ),
        ("echo Bearer abc", "echo Bearer ***"),
    ];
    for (input, expected) in cases {
        assert_eq!(redact(input), expected, "input: {input:?}");
    }
}

/// `curl -u user:pass` → `user:***`，三种拼法。
#[test]
fn redact_masks_basic_auth_user_pass() {
    let cases = [
        (
            "curl -u alice:hunter2 https://x",
            "curl -u alice:*** https://x",
        ),
        (
            "curl --user alice:hunter2 https://x",
            "curl --user alice:*** https://x",
        ),
        (
            "curl --user=alice:hunter2 https://x",
            "curl --user=alice:*** https://x",
        ),
        (
            "curl -ualice:hunter2 https://x",
            "curl -ualice:*** https://x",
        ),
        (r#"curl -u "alice:hunter2" x"#, r#"curl -u "alice:***" x"#),
        // 只有用户名：原样
        ("curl -u alice https://x", "curl -u alice https://x"),
    ];
    for (input, expected) in cases {
        assert_eq!(redact(input), expected, "input: {input:?}");
    }
}

/// JWT（三段 base64url，带 `.`）必须被掩。
#[test]
fn redact_masks_jwt_tokens() {
    let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
    assert_eq!(redact(&format!("curl -H x {jwt}")), "curl -H x ***");
    assert_eq!(
        redact(&format!("echo \"{jwt}\"")),
        "echo \"***\"",
        "quotes stay, value goes"
    );
    // 短一点但仍是三段 eyJ 的也掩
    assert_eq!(redact("echo eyJa.eyJb.c"), "echo ***");
}

#[test]
fn redact_truncates_to_limit() {
    let long = "a ".repeat(400);
    let out = redact(&long);
    assert!(out.chars().count() <= REDACTED_MAX_CHARS + 1);
    assert!(out.ends_with('…'));
}

#[test]
fn redact_never_leaks_token_value() {
    let out = redact("cargo run -- --token=SECRETVALUE123 --other=ok");
    assert!(!out.contains("SECRETVALUE123"));
    assert!(out.contains("--other=ok"));
}
