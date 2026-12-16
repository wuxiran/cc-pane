use super::*;

fn source(path: &str) -> DetectedSource {
    detect_source_from_path(path)
}

#[test]
fn npm_global_package_is_detected_from_real_path() {
    let detected =
        source("/Users/u/.nvm/versions/node/v24.8.0/lib/node_modules/@openai/codex/bin/codex.js");
    assert_eq!(
        detected,
        DetectedSource {
            source: InstallSource::Npm,
            package: Some("@openai/codex".into())
        }
    );
    let unscoped = source("/usr/local/lib/node_modules/opencode-ai/bin/opencode.exe");
    assert_eq!(unscoped.package.as_deref(), Some("opencode-ai"));
}

#[test]
fn bun_global_package_is_detected() {
    let detected =
        source("/Users/u/.bun/install/global/node_modules/@oh-my-pi/pi-coding-agent/dist/cli.js");
    assert_eq!(detected.source, InstallSource::Bun);
    assert_eq!(
        detected.package.as_deref(),
        Some("@oh-my-pi/pi-coding-agent")
    );
}

#[test]
fn homebrew_formula_and_cask_are_detected() {
    let formula = source("/opt/homebrew/Cellar/gemini-cli/0.1.9/libexec/lib/node_modules/@google/gemini-cli/dist/index.js");
    assert_eq!(
        formula,
        DetectedSource {
            source: InstallSource::Brew,
            package: Some("gemini-cli".into())
        }
    );
    let cask = source("/opt/homebrew/Caskroom/codex/0.169.0/codex-aarch64-apple-darwin");
    assert_eq!(
        cask,
        DetectedSource {
            source: InstallSource::BrewCask,
            package: Some("codex".into())
        }
    );
}

#[test]
fn windows_paths_are_normalized() {
    let detected =
        source(r"C:\Users\u\AppData\Roaming\npm\node_modules\@anthropic-ai\claude-code\cli.js");
    assert_eq!(
        detected.package.as_deref(),
        Some("@anthropic-ai/claude-code")
    );
}

#[test]
fn anything_else_is_native() {
    assert_eq!(
        source("/Users/u/.local/share/claude/versions/2.1.330").source,
        InstallSource::Native
    );
}

#[test]
fn update_command_follows_install_source() {
    let npm = DetectedSource {
        source: InstallSource::Npm,
        package: Some("@openai/codex".into()),
    };
    assert_eq!(
        update_command("codex", &npm).as_deref(),
        Some("npm install -g @openai/codex@latest")
    );
    let cask = DetectedSource {
        source: InstallSource::BrewCask,
        package: Some("codex".into()),
    };
    assert_eq!(
        update_command("codex", &cask).as_deref(),
        Some("brew upgrade --cask codex")
    );
    let native = DetectedSource {
        source: InstallSource::Native,
        package: None,
    };
    assert_eq!(
        update_command("claude", &native).as_deref(),
        Some("claude update")
    );
    assert_eq!(update_command("cursor", &native), None);
    // Freehand（uv tool / pipx / pip 装的 Python CLI）走自带的 `freehand update`
    assert_eq!(
        update_command("freehand", &native).as_deref(),
        Some("freehand update")
    );
    assert_eq!(known("freehand").unwrap().pypi_package, Some("freehand-ai"));
}

#[test]
fn scoped_npm_package_url_is_escaped() {
    assert_eq!(
        npm_latest_url("https://registry.npmjs.org", "@openai/codex"),
        "https://registry.npmjs.org/@openai%2Fcodex/latest",
    );
}

#[test]
fn cask_build_suffix_is_dropped() {
    assert_eq!(clean_brew_version("0.171.0,abc123"), "0.171.0");
    assert_eq!(clean_brew_version("1.19.6"), "1.19.6");
}
