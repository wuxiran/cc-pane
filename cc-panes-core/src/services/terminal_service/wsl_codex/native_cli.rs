//! 在 WSL 内把 CLI 名解析成原生 Linux 可执行文件，并识别「没装原生版」。

use cc_panes_paths::posix_quote;

/// 在 WSL 侧把 CLI 名解析成一个**原生 Linux** 可执行文件，解析结果写入 `$CCPANES_CLI_BIN`。
///
/// 为什么必须做这一步：WSL 默认开启 PATH interop，Windows 的整条 PATH 会追加到
/// WSL 的 PATH 上。发行版内没装某个 CLI 时，`claude` 会静默解析到 **Windows 那份**
/// （npm 生成的 shim，内容是 `exec ".../claude.exe" "$@"`）。它以 Windows 进程运行，
/// 于是把我们按 WSL 语境传进去的 POSIX 绝对路径按「当前盘符相对」解析：
/// cwd=/mnt/d/... 时 `--mcp-config /mnt/c/Users/x/.cc-panes/a.json` 变成
/// `D:\mnt\c\Users\x\.cc-panes\a.json` → 启动即 `MCP config file not found`。
/// 报错里既不提 Windows 也不提 WSL，看着像我们拼错了路径（实际路径两侧都对）。
///
/// 判定顺序（**魔数优先于文件名**）：ELF 头直接放行 → PE 头（`MZ`）拒 →
/// `.exe/.cmd/.bat` 后缀拒 → `/mnt/*` 下「exec 一个 .exe」的 npm shim 拒。
/// 魔数必须压过后缀：`@anthropic-ai/claude-code` 把**原生 Linux ELF** 就叫
/// `bin/claude.exe`（package.json 里 `bin` 无条件指向它），只看后缀会把
/// 唯一能用的那份判成 Windows 程序。反过来 npm 生成的 Windows shim 是
/// `#!/bin/sh` 文本（无魔数），所以还需要 `/mnt/*` + exec-.exe 这条。
/// 纯 JS 的 CLI（如 gemini）shim 走 `exec node .../x.js`，在 WSL 里由 Linux node
/// 执行、路径语义正确，属于**可用**，不能一律按 `/mnt/*` 拒掉。
///
/// 一个候选都不剩就带诊断信息 `exit 127`——宁可显式失败，
/// 也不要静默跑 Windows 版（那是本缺陷的全部成本来源）。
///
/// 第一行是机器可读标记（[`WSL_NATIVE_CLI_MISSING_MARKER`]）：pty-wait 线程据此判定
/// 「原生 CLI 缺失」并发 `nativeCliMissing` 告警。**不能靠 exit code**——实测 127 经
/// `systemd-run --scope` + wsl.exe 到 `process_for_wait.wait()` 时已变成 1。标记行刻意
/// 很短且独占一行：ConPTY 会按终端宽度把长行折行，折在中间的标记就匹配不到了。
pub(super) fn push_wsl_native_cli_resolution_prelude(
    remote_parts: &mut Vec<String>,
    command: &str,
) {
    remote_parts.push(format!(
        r#"CCPANES_CLI_NAME={cmd}
__ccpanes_is_windows_exe() {{
  case "$(head -c 4 "$1" 2>/dev/null | od -An -tx1 2>/dev/null | tr -d ' \n')" in
    7f454c46*) return 1 ;;
    4d5a*) return 0 ;;
  esac
  case "$1" in
    *.exe|*.EXE|*.cmd|*.CMD|*.bat|*.BAT) return 0 ;;
  esac
  case "$1" in
    /mnt/*)
      if head -c 4096 "$1" 2>/dev/null | grep -qiE '^[[:space:]]*exec[[:space:]].*\.(exe|cmd|bat)' ; then
        return 0
      fi
      ;;
  esac
  return 1
}}
CCPANES_CLI_BIN=""
CCPANES_CLI_REJECTED=""
for __ccpanes_cand in $(type -pa "$CCPANES_CLI_NAME" 2>/dev/null || true); do
  if __ccpanes_is_windows_exe "$__ccpanes_cand"; then
    CCPANES_CLI_REJECTED="$CCPANES_CLI_REJECTED $__ccpanes_cand"
  else
    CCPANES_CLI_BIN="$__ccpanes_cand"
    break
  fi
done
if [ -z "$CCPANES_CLI_BIN" ]; then
  echo "{marker} $CCPANES_CLI_NAME" >&2
  echo "[cc-panes] '$CCPANES_CLI_NAME' 在该 WSL 发行版内没有原生 Linux 版本。" >&2
  if [ -n "$CCPANES_CLI_REJECTED" ]; then
    echo "[cc-panes] PATH 上只找到 Windows 可执行文件（WSL PATH interop 从 Windows 继承）：$CCPANES_CLI_REJECTED" >&2
    echo "[cc-panes] Windows 程序在 WSL 内会把 /mnt/... 参数当成盘符相对路径（如 D:\\mnt\\c\\...），启动必然失败。" >&2
  fi
  echo "[cc-panes] 请在该发行版内安装原生 Linux 版 '$CCPANES_CLI_NAME' 后重试。" >&2
  exit 127
fi"#,
        cmd = posix_quote(command),
        marker = WSL_NATIVE_CLI_MISSING_MARKER,
    ));
}

/// 原生 CLI 解析失败时脚本打到 stderr 的机器可读标记，后跟 CLI 名。
/// 与 [`detect_native_cli_missing`] 配对；改任一边必须同步另一边。
pub(crate) const WSL_NATIVE_CLI_MISSING_MARKER: &str = "[cc-panes:native-cli-missing]";

/// 从会话输出尾部判定「WSL 内没有原生 Linux 版 CLI」，返回缺失的 CLI 名。
///
/// 只认 [`WSL_NATIVE_CLI_MISSING_MARKER`] 开头的整行（允许前导空白与 CR）；
/// 人类可读的那几行诊断文案不参与判定——它们会随文案调整、会被 ConPTY 折行。
pub(crate) fn detect_native_cli_missing(output_tail: &[String]) -> Option<String> {
    output_tail.iter().rev().find_map(|line| {
        let trimmed = line.trim_matches(|ch: char| ch.is_whitespace() || ch == '\r');
        let rest = trimmed.strip_prefix(WSL_NATIVE_CLI_MISSING_MARKER)?;
        let name = rest.split_whitespace().next()?;
        Some(name.trim_matches('\'').to_string())
    })
}

/// 给 `nativeCliMissing` 告警的一行修复命令（在 WSL 发行版内执行）。
/// 命令由适配器声明（docs/124），没有声明的给出通用提示，不猜包名。
pub(crate) fn native_cli_install_hint(cli_name: &str) -> String {
    cc_cli_adapters::descriptor_for_executable(cli_name)
        .and_then(|cli| cli.wsl_install_command())
        .unwrap_or_else(|| {
            format!("在该 WSL 发行版内安装原生 Linux 版 {cli_name}（当前 PATH 只有 Windows 版）")
        })
}
