use super::*;

fn redactor() -> Redactor {
    Redactor::new([7; 32])
}

fn redact(text: &str) -> (String, Vec<&'static str>) {
    let mut hits = Vec::new();
    let out = redactor().redact(text, &mut hits).into_owned();
    (out, hits.into_iter().map(|hit| hit.kind).collect())
}

#[test]
fn recognizes_each_vendor_key_shape() {
    let cases = [
        ("sk-ant-api03-AbCdEf0123456789abcdefGHIJ", "anthropic_key"),
        ("sk-proj-Abc123def456ghi789jkl012mno", "openai_key"),
        ("AKIAIOSFODNN7EXAMPLE", "aws_access_key"),
        ("ghp_0123456789abcdefghijABCDEFGHIJ0123456", "github_token"),
        ("github_pat_11ABCDEFG0123456789_abcdefghijklmnop", "github_token"),
        ("xoxb-1234567890-abcdefghij", "slack_token"),
        ("AIzaSyA0123456789abcdefghijklmnopqrstuv", "google_api_key"),
        (
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
            "jwt",
        ),
    ];
    for (secret, kind) in cases {
        let (out, kinds) = redact(&format!("value: {secret} end"));
        assert_eq!(kinds, vec![kind], "{secret}");
        assert!(!out.contains(secret), "{secret} leaked: {out}");
        assert!(out.starts_with("value: [REDACTED:") && out.ends_with("] end"));
    }
}

#[test]
fn structural_secrets_keep_their_surroundings() {
    let (out, kinds) = redact("git clone https://alice:hunter22@example.com/repo.git");
    assert_eq!(kinds, vec!["url_credentials"]);
    assert!(out.starts_with("git clone https://[REDACTED:url_credentials:"));
    assert!(out.ends_with("]@example.com/repo.git"));

    let (out, kinds) = redact("Authorization: Bearer abcDEF0123456789xyz.token");
    assert_eq!(kinds, vec!["bearer"]);
    assert!(out.starts_with("Authorization: Bearer [REDACTED:bearer:"));

    let pem = "-----BEGIN RSA PRIVATE KEY-----\nMIIEow\nabc\n-----END RSA PRIVATE KEY-----";
    let (out, kinds) = redact(&format!("key:\n{pem}\nok"));
    assert_eq!(kinds, vec!["private_key"]);
    assert!(!out.contains("MIIEow"));
    assert!(out.ends_with("\nok"));
}

#[test]
fn env_assignments_only_mask_sensitive_names_and_real_values() {
    let text = "DATABASE_PASSWORD=s3cretpass\nexport GITHUB_TOKEN='tok_abcdef'\nMAX_TOKENS=4096\nAPI_KEY=${API_KEY}\nDEBUG=true\nNAME=hello-world\nSECRET_KEY=\"quoted value\"";
    let (out, kinds) = redact(text);
    assert_eq!(kinds, vec!["env_secret"; 3]);
    assert!(out.contains("DATABASE_PASSWORD=[REDACTED:env_secret:"));
    assert!(out.contains("export GITHUB_TOKEN='[REDACTED:env_secret:"));
    assert!(out.contains("SECRET_KEY=\"[REDACTED:env_secret:"));
    assert!(out.contains("MAX_TOKENS=4096"));
    assert!(out.contains("API_KEY=${API_KEY}"));
    assert!(out.contains("NAME=hello-world"));
}

#[test]
fn env_values_extend_to_end_of_line_or_comment() {
    let text = "API_TOKEN=abc def ghi # rotate monthly\nDB_PASSWORD=p4ss#word1\r\nexport AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI  ";
    let (out, kinds) = redact(text);
    assert_eq!(kinds, vec!["env_secret"; 3], "{out}");
    assert!(out.contains("API_TOKEN=[REDACTED:env_secret:"));
    assert!(out.contains("] # rotate monthly\n"), "{out}");
    assert!(!out.contains("abc def") && !out.contains("p4ss") && !out.contains("wJalr"));
    assert!(out.contains("]\r\nexport AWS_SECRET_ACCESS_KEY=[REDACTED:env_secret:"));
}

#[test]
fn env_assignments_behind_tool_output_prefixes_are_masked() {
    let cases = [
        "     1\tDB_PASSWORD=s3cretpass",
        "     2→DB_PASSWORD=s3cretpass",
        "3:DB_PASSWORD=s3cretpass",
        ".env:3:DB_PASSWORD=s3cretpass",
        "+DB_PASSWORD=s3cretpass",
        "-export DB_PASSWORD=s3cretpass",
        " DB_PASSWORD=s3cretpass",
    ];
    for line in cases {
        let (out, kinds) = redact(line);
        assert_eq!(kinds, vec!["env_secret"], "{line}");
        assert!(!out.contains("s3cretpass"), "{line} leaked: {out}");
    }
    // 普通文字里的赋值不是工具前缀，不动。
    let prose = "Step 1: set DB_PASSWORD=s3cretpass in your shell";
    assert_eq!(redact(prose), (prose.to_string(), Vec::new()));
}

#[test]
fn python_keyword_arguments_are_not_env_secrets() {
    let cases = [
        "    key=lambda item: item[1],",
        "    key=lambda item: item.score",
        "    api_key=os.environ[\"X\"],",
        "    password=password,",
        "    token=self.token,",
        "    token=self.token",
        "    sort_key=operator.itemgetter(1),",
        "    foreign_key=\"users.id\",",
        "    primary_key=False,",
        "    secret_key=settings.SECRET_KEY",
        // 全大写名字但值是代码 / 后面还有别的东西：同样不动。
        "API_KEY=os.environ[\"X\"],",
        "PRIMARY_KEY=False,",
        "FOREIGN_KEY=\"users.id\",",
        "SECRET_KEY=get_secret()",
        "TOKEN_MAP={\"a\": 1}",
        "PASSWORD=a; rm -rf x",
    ];
    for line in cases {
        let (out, kinds) = redact(line);
        assert!(kinds.is_empty(), "{line} → {kinds:?}");
        assert_eq!(out, line);
    }
    let block = cases.join("\n");
    let (out, kinds) = redact(&format!("sorted(\n{block}\n)"));
    assert!(kinds.is_empty(), "{kinds:?}");
    assert!(out.contains("key=lambda item: item[1],"));
}

#[test]
fn url_credentials_with_empty_user_are_redacted() {
    let (out, kinds) = redact("REDIS_URL redis://:s3cretpass@cache.local:6379/0");
    assert_eq!(kinds, vec!["url_credentials"]);
    assert!(!out.contains("s3cretpass"), "{out}");
    assert!(out.ends_with("]@cache.local:6379/0"));
}

#[test]
fn ordinary_code_and_prose_are_untouched() {
    let text = "fn task_management_system_design() {}\nlet key = os.environ[\"API_KEY\"]\nuser@example.com\nBearer token authentication is described below.\nsk-learn is a library";
    let (out, kinds) = redact(text);
    assert!(kinds.is_empty(), "{kinds:?}");
    assert_eq!(out, text);
}

#[test]
fn replacement_is_deterministic_and_idempotent() {
    let text =
        "a sk-ant-api03-AbCdEf0123456789abcdefGHIJ b sk-ant-api03-AbCdEf0123456789abcdefGHIJ";
    let (first, _) = redact(text);
    let (second, _) = redact(text);
    assert_eq!(first, second);
    let parts: Vec<&str> = first.split(' ').collect();
    assert_eq!(parts[1], parts[3], "same secret → same placeholder");
    let (again, kinds) = redact(&first);
    assert!(kinds.is_empty());
    assert_eq!(again, first);
}

#[test]
fn fingerprint_depends_on_process_key() {
    let secret = "sk-ant-api03-AbCdEf0123456789abcdefGHIJ";
    let mut hits = Vec::new();
    let a = Redactor::new([1; 32])
        .redact(secret, &mut hits)
        .into_owned();
    let b = Redactor::new([2; 32])
        .redact(secret, &mut hits)
        .into_owned();
    assert_ne!(a, b);
}

#[test]
fn unchanged_text_is_borrowed() {
    let mut hits = Vec::new();
    assert!(matches!(
        redactor().redact("nothing here", &mut hits),
        Cow::Borrowed(_)
    ));
}
