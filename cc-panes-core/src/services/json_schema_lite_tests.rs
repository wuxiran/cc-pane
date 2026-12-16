use super::*;
use serde_json::json;

fn schema() -> Value {
    json!({
        "type": "object",
        "required": ["files", "passed"],
        "additionalProperties": false,
        "properties": {
            "files": {"type": "array", "items": {"type": "string"}, "minItems": 1},
            "passed": {"type": "boolean"},
            "pr": {"type": ["integer", "null"], "minimum": 1},
            "verdict": {"enum": ["approve", "reject"]}
        }
    })
}

#[test]
fn accepts_a_conforming_result() {
    let value = json!({"files": ["a.rs"], "passed": true, "pr": 12, "verdict": "approve"});
    assert!(validate(&schema(), &value).is_ok());
    assert!(validate(
        &schema(),
        &json!({"files": ["a"], "passed": false, "pr": null})
    )
    .is_ok());
}

#[test]
fn reports_missing_wrong_type_and_extra_properties_with_pointers() {
    let errors = validate(&schema(), &json!({"files": [1], "pr": 1.5, "extra": 1})).unwrap_err();
    let joined = errors.join("\n");
    assert!(
        joined.contains("missing required property 'passed'"),
        "{joined}"
    );
    assert!(
        joined.contains("/files/0: expected type string"),
        "{joined}"
    );
    assert!(
        joined.contains("/pr: expected type integer|null"),
        "{joined}"
    );
    assert!(joined.contains("unexpected property 'extra'"), "{joined}");
}

#[test]
fn checks_enum_bounds_and_lengths() {
    let errors = validate(
        &schema(),
        &json!({"files": [], "passed": true, "pr": 0, "verdict": "maybe"}),
    )
    .unwrap_err()
    .join("\n");
    assert!(errors.contains("at least 1 items"));
    assert!(errors.contains("less than minimum"));
    assert!(errors.contains("not one of the allowed values"));
    let text = json!({"type": "string", "minLength": 2, "maxLength": 3});
    assert!(validate(&text, &json!("a")).is_err());
    assert!(validate(&text, &json!("abcd")).is_err());
    assert!(validate(&text, &json!("ab")).is_ok());
}

#[test]
fn unknown_keywords_are_ignored_and_schema_shape_is_checked() {
    let lenient = json!({"type": "string", "format": "uri", "pattern": "^x"});
    assert!(validate(&lenient, &json!("anything")).is_ok());
    assert!(check_schema(&json!({})).is_ok());
    assert!(check_schema(&json!("string")).is_err());
    assert!(check_schema(&json!([])).is_err());
}
