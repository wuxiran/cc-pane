//! 识别规则：目录名 + 旁边的项目文件一起匹配才算，宁可漏掉也不误删。
//! 规则表对齐 kondo（MIT），逐条对照见 tests.rs。只有可能装着成品或存档的目录不收：
//! Unity 的 Build(s)、Unreal 的 Binaries / Build / Saved、Jupyter 的 .ipynb_checkpoints。
use crate::models::disk_cleanup::DiskArtifactCategory::{self, Build, Cache, Dependencies};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

pub(super) const CARGO: &str = "Cargo";
pub(super) const CACHE_TAG: &str = "CACHEDIR.TAG";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Match {
    pub tool: &'static str,
    pub category: DiskArtifactCategory,
}

/// (目录名，可带上级如 `ios/build`, 同级需要存在的文件之一；`*.ext` 按扩展名, 工具名, 类别)
type Rule = (
    &'static str,
    &'static [&'static str],
    &'static str,
    DiskArtifactCategory,
);

const NODE: &[&str] = &["package.json"];
const GRADLE: &[&str] = &[
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "settings.gradle.kts",
];
const DOTNET: &[&str] = &["*.csproj", "*.fsproj", "*.vbproj"];
const FLUTTER: &[&str] = &["pubspec.yaml"];
const MIX: &[&str] = &["mix.exs"];
const UNITY: &[&str] = &["Assembly-CSharp.csproj"];

const RULES: &[Rule] = &[
    (".xwin-cache", &["Cargo.toml"], "cargo-xwin", Cache),
    ("project/target", &["build.sbt"], "sbt", Build),
    (".metro", NODE, "React Native", Cache),
    ("ios/build", NODE, "React Native", Build),
    ("ios/DerivedData", NODE, "React Native", Build),
    ("__pypackages__", &[], "Python", Dependencies),
    ("zig-out", &["build.zig"], "Zig", Build),
    (".elixir-tools", MIX, "Elixir", Cache),
    (".elixir_ls", MIX, "Elixir", Cache),
    (".lexical", MIX, "Elixir", Cache),
    (".swiftpm", &["Package.swift"], "Swift", Cache),
    ("linux/flutter/ephemeral", FLUTTER, "Flutter", Cache),
    ("windows/flutter/ephemeral", FLUTTER, "Flutter", Cache),
    (
        ".terraform",
        &[".terraform.lock.hcl"],
        "Terraform",
        Dependencies,
    ),
    ("Obj", UNITY, "Unity", Cache),
    ("Logs", UNITY, "Unity", Cache),
    ("MemoryCaptures", UNITY, "Unity", Cache),
    ("target", &["Cargo.toml"], CARGO, Build),
    ("target", &["pom.xml"], "Maven", Build),
    ("target", &["build.sbt"], "sbt", Build),
    ("node_modules", NODE, "Node", Dependencies),
    (".next", NODE, "Next.js", Build),
    (".nuxt", NODE, "Nuxt", Build),
    (".svelte-kit", NODE, "SvelteKit", Build),
    (".angular", NODE, "Angular", Cache),
    (".turbo", NODE, "Turborepo", Cache),
    (".parcel-cache", NODE, "Parcel", Cache),
    (".expo", NODE, "Expo", Cache),
    ("build", GRADLE, "Gradle", Build),
    (".gradle", GRADLE, "Gradle", Cache),
    ("cmake-build-debug", &["CMakeLists.txt"], "CMake", Build),
    ("cmake-build-release", &["CMakeLists.txt"], "CMake", Build),
    ("__pycache__", &[], "Python", Cache),
    (".mypy_cache", &[], "Python", Cache),
    (".pytest_cache", &[], "Python", Cache),
    (".ruff_cache", &[], "Python", Cache),
    (
        ".tox",
        &["tox.ini", "pyproject.toml", "setup.cfg"],
        "Python",
        Dependencies,
    ),
    (".nox", &["noxfile.py"], "Python", Dependencies),
    (
        ".pixi",
        &["pixi.toml", "pyproject.toml"],
        "Pixi",
        Dependencies,
    ),
    ("vendor", &["composer.json"], "Composer", Dependencies),
    ("Pods", &["Podfile"], "CocoaPods", Dependencies),
    (".build", &["Package.swift"], "Swift", Build),
    ("build", &["pubspec.yaml"], "Flutter", Build),
    (".dart_tool", &["pubspec.yaml"], "Flutter", Cache),
    ("_build", &["mix.exs"], "Elixir", Build),
    ("zig-cache", &["build.zig"], "Zig", Cache),
    (".zig-cache", &["build.zig"], "Zig", Cache),
    (".stack-work", &["stack.yaml"], "Stack", Build),
    (
        "dist-newstyle",
        &["cabal.project", "*.cabal"],
        "Cabal",
        Build,
    ),
    (".godot", &["project.godot"], "Godot", Cache),
    ("bin", DOTNET, ".NET", Build),
    ("obj", DOTNET, ".NET", Build),
    ("Library", UNITY, "Unity", Cache),
    ("Temp", UNITY, "Unity", Cache),
    ("DerivedDataCache", &["*.uproject"], "Unreal", Cache),
    ("Intermediate", &["*.uproject"], "Unreal", Build),
];

/// `files` 是 `dir` 同级的文件名。
pub(super) fn classify_with(dir: &Path, files: &[String]) -> Option<Match> {
    if is_tagged_cargo_target(dir) {
        return Some(Match {
            tool: CARGO,
            category: Build,
        });
    }
    let name = dir.file_name()?.to_str()?;
    let hit = RULES.iter().find(|(rule_name, markers, ..)| {
        if *rule_name == name {
            return markers.is_empty() || markers.iter().any(|m| has_marker(files, m));
        }
        rule_name.contains('/')
            && dir.ends_with(rule_name)
            && dir
                .ancestors()
                .nth(rule_name.split('/').count())
                .is_some_and(|base| markers.iter().any(|m| base.join(m).is_file()))
    });
    if let Some((_, _, tool, category)) = hit {
        return Some(Match {
            tool,
            category: *category,
        });
    }
    if dir.join("pyvenv.cfg").is_file() {
        return Some(Match {
            tool: "Python venv",
            category: Dependencies,
        });
    }
    if name.starts_with("build") && dir.join("CMakeCache.txt").is_file() {
        return Some(Match {
            tool: "CMake",
            category: Build,
        });
    }
    None
}

pub(super) fn classify(dir: &Path) -> Option<Match> {
    let files = fs::read_dir(dir.parent()?)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect::<Vec<_>>();
    classify_with(dir, &files)
}

fn has_marker(files: &[String], marker: &str) -> bool {
    match marker.strip_prefix('*') {
        Some(suffix) => files.iter().any(|file| file.ends_with(suffix)),
        None => files.iter().any(|file| file == marker),
    }
}

/// cargo 建目录时会写自己的标记，改名或放到仓库外都认得出。
pub(super) fn is_tagged_cargo_target(dir: &Path) -> bool {
    let Ok(file) = fs::File::open(dir.join(CACHE_TAG)) else {
        return false;
    };
    let mut text = String::new();
    file.take(512).read_to_string(&mut text).is_ok() && text.contains("created by cargo")
}

/// 清理时真正要删的条目，以及认不出来、要保留的条目名。
///
/// 只有 cargo 目录逐条辨认：它常放在仓库外被长期共用，里面会混进别人存的东西。
pub(super) fn split_entries(
    dir: &Path,
    tool: &str,
) -> std::io::Result<(Vec<PathBuf>, Vec<String>)> {
    if tool != CARGO {
        return Ok((vec![dir.to_path_buf()], Vec::new()));
    }
    let mut removable = Vec::new();
    let mut kept = Vec::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == CACHE_TAG {
            continue;
        }
        if is_cargo_entry(&entry.path(), &name) {
            removable.push(entry.path());
        } else {
            kept.push(name);
        }
    }
    kept.sort();
    Ok((removable, kept))
}

fn is_cargo_entry(path: &Path, name: &str) -> bool {
    const KNOWN: &[&str] = &[
        ".rustc_info.json",
        ".cargo-lock",
        ".future-incompat-report.json",
        ".cargo-build-lock",
        ".cargo-artifact-lock",
        "tmp",
        "doc",
        "package",
        "nextest",
        "rust-analyzer",
    ];
    if KNOWN.contains(&name) || name.starts_with("flycheck") {
        return true;
    }
    is_cargo_profile(path)
        || fs::read_dir(path).is_ok_and(|children| {
            children.flatten().any(|child| {
                child.file_type().is_ok_and(|kind| kind.is_dir()) && is_cargo_profile(&child.path())
            })
        })
}

fn is_cargo_profile(path: &Path) -> bool {
    path.join(".fingerprint").is_dir() || path.join(".cargo-lock").is_file()
}
