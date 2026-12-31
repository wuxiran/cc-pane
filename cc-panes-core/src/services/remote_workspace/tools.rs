//! 给 Claude 用的远端工具。文件类工具限定在工作空间根目录内；要碰别处只能走 `run`，
//! 而 `run` 会按 Claude 的权限模式逐次确认。

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use cc_panes_paths::posix_quote;
use serde_json::{json, Map, Value};

use super::paths::RemoteRoot;
use super::shell::{ps_text, Cancel, ExecResult, Outcome, RemoteShell, POSIX_LOGIN};

const MAX_FILE: u64 = 5 * 1024 * 1024;
const MAX_READ_OUTPUT: usize = 60 * 1024;
const DEFAULT_READ_LINES: usize = 2000;
const MAX_RESULTS: usize = 200;
const DEFAULT_TIMEOUT: u64 = 120;
const MAX_TIMEOUT: u64 = 600;
const QUERY_TIMEOUT: Duration = Duration::from_secs(60);

pub struct RemoteTools {
    shell: RemoteShell,
    root: RemoteRoot,
}

pub fn definitions(root: &RemoteRoot) -> Value {
    let shell = if root.is_windows() {
        "PowerShell"
    } else {
        "shell"
    };
    let string = |text: &str| json!({ "type": "string", "description": text });
    let path = "Path relative to the project root, or absolute inside it";
    let tool =
        |name: &str, description: String, read_only: bool, properties: Value, required: Value| {
            json!({
                "name": name,
                "description": description,
                "annotations": { "readOnlyHint": read_only },
                "inputSchema": {
                    "type": "object", "properties": properties, "required": required,
                    "additionalProperties": false,
                },
            })
        };
    json!([
        tool("read", "Read a text file of the remote project. Lines are numbered.".into(), true, json!({
            "path": string(path),
            "offset": { "type": "integer", "minimum": 1, "description": "First line to return" },
            "limit": { "type": "integer", "minimum": 1, "description": "Number of lines (default 2000)" },
        }), json!(["path"])),
        tool("list", "List a directory of the remote project.".into(), true, json!({ "path": string(path) }), json!([])),
        tool("find", "Find files of the remote project by glob, e.g. `*.rs` or `src/**/*.ts`. Skips git-ignored files in a git repository.".into(), true,
            json!({ "glob": string("Glob; without a slash it matches file names at any depth") }), json!(["glob"])),
        tool("search", "Search file contents of the remote project with a regular expression.".into(), true, json!({
            "pattern": string("Regular expression"),
            "path": string("Directory or file to search (default: project root)"),
        }), json!(["pattern"])),
        tool("write", "Create or overwrite a file of the remote project.".into(), false,
            json!({ "path": string(path), "content": string("Full file content") }), json!(["path", "content"])),
        tool("edit", "Replace exact text in a file of the remote project. `old_text` must occur exactly once unless `replace_all` is true. Read the file first; do not include line numbers.".into(), false, json!({
            "path": string(path), "old_text": string("Exact text to replace"), "new_text": string("Replacement"),
            "replace_all": { "type": "boolean" },
        }), json!(["path", "old_text", "new_text"])),
        tool("run", format!("Run a {shell} command on the remote machine, starting in the project root. Use `background` for anything that may exceed the timeout (training, builds, servers): it returns a job id for `job` and keeps running after this session ends."), false, json!({
            "command": string("Command to run"),
            "cwd": string("Working directory inside the project (default: project root)"),
            "timeout_seconds": { "type": "integer", "minimum": 1, "maximum": MAX_TIMEOUT, "description": "Default 120" },
            "background": { "type": "boolean" },
        }), json!(["command"])),
        tool("job", "Show the state and latest output of a background job.".into(), true,
            json!({ "id": string("Job id returned by `run`") }), json!(["id"])),
        tool("stop_job", "Stop a background job and its child processes.".into(), false,
            json!({ "id": string("Job id returned by `run`") }), json!(["id"])),
    ])
}

impl RemoteTools {
    pub fn new(shell: RemoteShell, root: RemoteRoot) -> Self {
        Self { shell, root }
    }

    pub fn root(&self) -> &RemoteRoot {
        &self.root
    }

    pub fn call(&self, name: &str, arguments: &Value, cancel: &Cancel) -> Result<String> {
        let empty = Map::new();
        let args = Args(arguments.as_object().unwrap_or(&empty));
        match name {
            "read" => self.read(&args),
            "list" => self.list(&args),
            "find" => self.find(args.text("glob")?),
            "search" => self.search(args.text("pattern")?, args.optional("path").unwrap_or(".")),
            "write" => self.write(args.text("path")?, args.text("content")?),
            "edit" => self.edit(&args),
            "run" => self.run(&args, cancel),
            "job" => self.job(args.text("id")?, false),
            "stop_job" => self.job(args.text("id")?, true),
            other => bail!("Unknown tool: {other}"),
        }
    }

    fn read(&self, args: &Args) -> Result<String> {
        let path = self.root.resolve(args.text("path")?)?;
        let bytes = self.shell.read_bytes(&path, MAX_FILE)?;
        if bytes.iter().take(8192).any(|byte| *byte == 0) {
            bail!("{path} is a binary file");
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut output = numbered(
            &text,
            args.number("offset").unwrap_or(1).max(1) as usize,
            args.number("limit")
                .map_or(DEFAULT_READ_LINES, |limit| limit as usize),
        );
        if matches!(text, std::borrow::Cow::Owned(_)) {
            output.push_str(
                "\n[not UTF-8: some characters are shown as \u{fffd}. `write` and `edit` refuse this file; use `run`]",
            );
        }
        Ok(output)
    }

    fn list(&self, args: &Args) -> Result<String> {
        let path = self.root.resolve(args.optional("path").unwrap_or("."))?;
        let entries = self.shell.list_dir(&path)?;
        let mut lines = vec![path];
        for (name, is_dir, size) in entries.iter().take(1000) {
            lines.push(if *is_dir {
                format!("{name}/")
            } else {
                format!("{name}  {size}")
            });
        }
        if entries.len() > 1000 {
            lines.push(format!("[{} more entries]", entries.len() - 1000));
        }
        Ok(lines.join("\n"))
    }

    fn write(&self, path: &str, content: &str) -> Result<String> {
        let path = self.root.resolve(path)?;
        // GBK / UTF-16 的文件读出来已经丢了字符，整份写回会毁掉原文
        if let Some(head) = self.shell.read_head(&path, MAX_FILE)? {
            if !is_utf8_text(&head) {
                bail!("{path} exists and is not UTF-8 text, so it was left unchanged; use `run` to convert or replace it");
            }
        }
        self.shell
            .write_bytes(self.root.is_windows(), &path, content.as_bytes())?;
        Ok(format!("Wrote {} bytes to {path}", content.len()))
    }

    fn edit(&self, args: &Args) -> Result<String> {
        let path = self.root.resolve(args.text("path")?)?;
        let text = String::from_utf8(self.shell.read_bytes(&path, MAX_FILE)?)
            .map_err(|_| anyhow!("{path} is not UTF-8; edit it with `run`"))?;
        let (updated, count) = replace_text(
            &text,
            args.text("old_text")?,
            args.text("new_text")?,
            args.flag("replace_all"),
        )
        .with_context(|| format!("Cannot edit {path}"))?;
        self.shell
            .write_bytes(self.root.is_windows(), &path, updated.as_bytes())?;
        Ok(format!("Replaced {count} occurrence(s) in {path}"))
    }

    fn find(&self, glob: &str) -> Result<String> {
        let glob = glob.replace('\\', "/");
        let glob = glob.trim_start_matches("./");
        let pathspec = if glob.contains('/') {
            format!(":(glob){glob}")
        } else {
            format!(":(glob)**/{glob}")
        };
        let script = if self.root.is_windows() {
            format!(
                "{}\n$g={};$spec={};\
$in=$false;if(Get-Command git -EA SilentlyContinue){{$null=git rev-parse --git-dir 2>$null;$in=$LASTEXITCODE -eq 0}}\n\
if($in){{git -c core.quotepath=off ls-files -co --exclude-standard -- $spec|Select-Object -First {limit}}}\
else{{$r=(Get-Location).Path.TrimEnd('\\').Length+1;$like=$g.Replace('**/','*');\
Get-ChildItem -Recurse -File -Force -EA SilentlyContinue|ForEach-Object{{$p=$_.FullName.Substring($r).Replace('\\','/');\
if($g.Contains('/')){{if($p -like $like){{$p}}}}elseif($_.Name -like $g){{$p}}}}|Select-Object -First {limit}}}\n$global:LASTEXITCODE=0",
                self.enter(self.root.as_str()),
                ps_text(glob),
                ps_text(&pathspec),
                limit = MAX_RESULTS + 1,
            )
        } else {
            let fallback = if glob.contains('/') {
                format!(
                    "-path {}",
                    posix_quote(&format!("./{}", glob.replace("**/", "*")))
                )
            } else {
                format!("-name {}", posix_quote(glob))
            };
            format!(
                "{}\nif git rev-parse --git-dir >/dev/null 2>&1; then git -c core.quotepath=off ls-files -co --exclude-standard -- {}; \
else find . -type f {fallback} 2>/dev/null; fi | head -n {}",
                self.enter(self.root.as_str()),
                posix_quote(&pathspec),
                MAX_RESULTS + 1,
            )
        };
        self.query(&script, "No files match")
    }

    fn search(&self, pattern: &str, path: &str) -> Result<String> {
        if pattern.is_empty() {
            bail!("`pattern` is empty");
        }
        let path = self.root.resolve(path)?;
        let script = if self.root.is_windows() {
            // 模式经文件传给 rg / git：PowerShell 5.1 传原生参数时会弄坏双引号
            format!(
                "{}\n$p={};$t={};$f=[IO.Path]::GetTempFileName();\
[IO.File]::WriteAllText($f,$p,(New-Object Text.UTF8Encoding $false));\n\
try{{if(Get-Command rg -EA SilentlyContinue){{$o=rg -n --no-heading --color never -M 400 -f $f -- $t|Select-Object -First {limit}}}\
else{{$in=$false;if(Get-Command git -EA SilentlyContinue){{$null=git rev-parse --git-dir 2>$null;$in=$LASTEXITCODE -eq 0}}\n\
if($in){{$o=git -c core.quotepath=off grep -n -I -E --untracked -f $f -- $t|Select-Object -First {limit}}}\
else{{$o=Get-ChildItem -LiteralPath $t -Recurse -File -EA SilentlyContinue|Where-Object{{$_.Length -lt 5MB}}|\
Select-String -Pattern $p -EA Stop|Select-Object -First {limit}|ForEach-Object{{\"$($_.Path):$($_.LineNumber):$($_.Line)\"}}}}}};\
$code=$LASTEXITCODE;$o}}finally{{Remove-Item $f -EA SilentlyContinue}}\n\
if($o -or $code -eq 1){{$global:LASTEXITCODE=0}}",
                self.enter(self.root.as_str()),
                ps_text(pattern),
                ps_text(&path),
                limit = MAX_RESULTS + 1,
            )
        } else {
            let (pattern, path) = (posix_quote(pattern), posix_quote(&path));
            format!(
                "{}\nif command -v rg >/dev/null 2>&1; then rg -n --no-heading --color never -M 400 -e {pattern} -- {path}; \
elif git rev-parse --git-dir >/dev/null 2>&1; then git -c core.quotepath=off grep -n -I -E --untracked -e {pattern} -- {path}; \
else grep -rnIE -e {pattern} -- {path}; fi | head -n {}",
                self.enter(self.root.as_str()),
                MAX_RESULTS + 1,
            )
        };
        self.query(&script, "No matches")
    }

    fn query(&self, script: &str, empty: &str) -> Result<String> {
        let result = self
            .shell
            .run_internal(self.root.is_windows(), script, QUERY_TIMEOUT)?;
        match &result.outcome {
            Outcome::Exited(_) => {}
            Outcome::Signaled(signal) => bail!("The search was killed by signal {signal}"),
            _ => bail!("Timed out; narrow the path or pattern"),
        }
        if result.stdout.trim().is_empty() {
            let stderr = result.stderr.trim();
            if !stderr.is_empty() {
                bail!("{stderr}");
            }
            return Ok(empty.to_string());
        }
        let lines: Vec<&str> = result
            .stdout
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        let mut text = lines
            .iter()
            .take(MAX_RESULTS)
            .map(|line| line.trim_end().chars().take(400).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        if lines.len() > MAX_RESULTS {
            text.push_str(&format!(
                "\n[more than {MAX_RESULTS} results; narrow the query]"
            ));
        }
        Ok(text)
    }

    fn run(&self, args: &Args, cancel: &Cancel) -> Result<String> {
        let command = args.text("command")?;
        let cwd = self.root.resolve(args.optional("cwd").unwrap_or("."))?;
        if args.flag("background") {
            return self.start_job(command, &cwd);
        }
        let timeout = args
            .number("timeout_seconds")
            .unwrap_or(DEFAULT_TIMEOUT)
            .clamp(1, MAX_TIMEOUT);
        let script = format!("{}\n{command}", self.enter(&cwd));
        report(
            &self.shell.run_login(
                self.root.is_windows(),
                &script,
                Duration::from_secs(timeout),
                cancel,
            )?,
            timeout,
        )
    }

    /// 切到目录；失败时整段脚本终止，不会在别的目录里执行后面的命令。
    fn enter(&self, dir: &str) -> String {
        if self.root.is_windows() {
            format!(
                "Set-Location -LiteralPath {} -ErrorAction Stop",
                ps_text(dir)
            )
        } else {
            format!("cd {} || exit 1", posix_quote(dir))
        }
    }

    fn start_job(&self, command: &str, cwd: &str) -> Result<String> {
        let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
        let enter = self.enter(cwd);
        let body = format!("{enter}\n{command}");
        let script = if self.root.is_windows() {
            let wrapped = format!(
                "$u=New-Object Text.UTF8Encoding $false;[Console]::OutputEncoding=$u;$OutputEncoding=$u;$ProgressPreference='SilentlyContinue'\n\
$code=0;try{{& {{\n{body}\n}};$code=[int]$LASTEXITCODE}}catch{{[Console]::Error.WriteLine(($_|Out-String));$code=1}}\n\
[IO.File]::WriteAllText([IO.Path]::ChangeExtension($PSCommandPath,'.exit'),\"$code\")"
            );
            // 经 WMI 启动：sshd 断开时会结束它名下的全部子进程，WMI 起的不在其中
            format!(
                "{WINDOWS_JOBS}$b=Join-Path $d '{id}'\n\
[IO.File]::WriteAllText(\"$b.ps1\",{},(New-Object Text.UTF8Encoding $true))\n\
$c='cmd.exe /d /s /c \"powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"'+$b+'.ps1\" > \"'+$b+'.log\" 2>&1\"'\n\
$r=Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{CommandLine=$c;CurrentDirectory=$d}} -ErrorAction Stop\n\
if($r.ReturnValue -ne 0){{throw \"Cannot start the job (error $($r.ReturnValue))\"}}\n\
[IO.File]::WriteAllText(\"$b.pid\",\"$($r.ProcessId)\")\n\"$b.log\"",
                ps_text(&wrapped),
            )
        } else {
            posix_job_script(&id, &enter, command)
        };
        let result = self
            .shell
            .run_internal(self.root.is_windows(), &script, QUERY_TIMEOUT)?;
        if !result.succeeded() {
            bail!("Cannot start the background job: {}", result.stderr.trim());
        }
        Ok(format!("Started job {id}\nLog: {}", result.stdout.trim()))
    }

    fn job(&self, id: &str, stop: bool) -> Result<String> {
        if id.len() != 12 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            bail!("Invalid job id: {id}");
        }
        let script = if self.root.is_windows() {
            let stop = if stop {
                "if($alive){$null=taskkill /T /F /PID $n;$alive=$false;$global:LASTEXITCODE=0;'stopped'}else{'already finished'}"
            } else {
                ""
            };
            // pid 会被系统重用：进程创建时间晚于 pid 文件就不是我们的任务
            format!(
                "{WINDOWS_JOBS}$b=Join-Path $d '{id}'\nif(-not(Test-Path \"$b.pid\")){{throw 'No such job'}}\n\
$n=[int](Get-Content \"$b.pid\");$q=Get-Process -Id $n -EA SilentlyContinue\n\
$alive=$q -and -not(Test-Path \"$b.exit\") -and $q.StartTime -le (Get-Item \"$b.pid\").LastWriteTime.AddSeconds(5)\n{stop}\n\
if(Test-Path \"$b.exit\"){{\"state: exited with code $(Get-Content \"$b.exit\")\"}}elseif($alive){{'state: running'}}else{{'state: ended without an exit code'}}\n\
\"log: $b.log\";''\n\
if(Test-Path \"$b.log\"){{$f=[IO.File]::Open(\"$b.log\",'Open','Read','ReadWrite');$k=[Math]::Min($f.Length,16384);$null=$f.Seek(-$k,'End');\
$a=New-Object byte[] $k;$null=$f.Read($a,0,$k);$f.Close();[Text.Encoding]::UTF8.GetString($a)}}"
            )
        } else {
            let stop = if stop {
                "if [ -n \"$alive\" ]; then kill -TERM -- -\"$n\" 2>/dev/null || { pkill -TERM -P \"$n\"; kill -TERM \"$n\"; }; alive=; echo stopped; else echo 'already finished'; fi"
            } else {
                ":"
            };
            format!(
                "{POSIX_JOBS}b=\"$d/{id}\"\n[ -f \"$b.pid\" ] || {{ echo 'No such job' >&2; exit 1; }}\n\
n=$(cat \"$b.pid\"); alive=; if [ ! -f \"$b.exit\" ] && ps -ww -o command= -p \"$n\" 2>/dev/null | grep -q CCP_JOB; then alive=1; fi\n{stop}\n\
if [ -f \"$b.exit\" ]; then echo \"state: exited with code $(cat \"$b.exit\")\"; elif [ -n \"$alive\" ]; then echo 'state: running'; else echo 'state: ended without an exit code'; fi\n\
echo \"log: $b.log\"; echo; tail -c 16384 \"$b.log\" 2>/dev/null; exit 0"
            )
        };
        let result = self
            .shell
            .run_internal(self.root.is_windows(), &script, QUERY_TIMEOUT)?;
        if !result.succeeded() {
            bail!("{}", result.stderr.trim());
        }
        Ok(result.stdout)
    }
}

const WINDOWS_JOBS: &str =
    "$d=Join-Path $env:TEMP 'ccpanes-jobs';$null=New-Item -ItemType Directory -Force $d\n";
const POSIX_JOBS: &str =
    "d=\"${TMPDIR:-/tmp}\"; d=\"${d%/}/ccpanes-jobs-$(id -u)\"; (umask 077; mkdir -p \"$d\"); \
[ -O \"$d\" ] || { echo 'Job directory belongs to another user' >&2; exit 1; }\n";

/// 任务目录只有自己能进，但任务本身沿用用户的 umask。外层固定用 sh：记录退出码和「命令有没有
/// 真的开始」都不依赖登录 shell 的语法，也不受 zsh 把后台任务降优先级的影响。
fn posix_job_script(id: &str, enter: &str, command: &str) -> String {
    let body = format!("touch \"$CCP_JOB.run\"\n{enter}\n{command}");
    let wrapper = format!(
        "s=$1; ({POSIX_LOGIN}); c=$?; if [ ! -f \"$CCP_JOB.run\" ]; then \
echo \"The command did not run: check the login shell startup files\" >&2; c=127; fi; \
echo $c > \"$CCP_JOB.exit\""
    );
    format!(
        "{POSIX_JOBS}b=\"$d/{id}\"; export CCP_JOB=\"$b\"\n\
if command -v setsid >/dev/null 2>&1; then set -- setsid; \
elif command -v perl >/dev/null 2>&1; then set -- perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV'; else set --; fi\n\
(trap '' HUP; exec \"$@\" sh -c {} CCP_JOB {} >\"$b.log\" 2>&1 </dev/null) &\n\
echo $! >\"$b.pid\"; echo \"$b.log\"",
        posix_quote(&wrapper),
        posix_quote(&body),
    )
}

/// 被信号终止必须当作失败：没有退出码，也没有「成功」可言。
fn report(result: &ExecResult, timeout: u64) -> Result<String> {
    let stopped = |stopped: &bool| {
        if *stopped {
            "It was stopped on the remote machine"
        } else {
            "It may still be running on the remote machine"
        }
    };
    let mut text = match &result.outcome {
        Outcome::Exited(code) => format!("exit code: {code}\n"),
        Outcome::Signaled(signal) => {
            format!("The command was killed by signal {signal} and did not finish.\n")
        }
        Outcome::TimedOut { stopped: done } => format!(
            "Timed out after {timeout}s. {}; use `background: true` for long commands.\n",
            stopped(done)
        ),
        Outcome::Cancelled { stopped: done } => format!("Cancelled. {}.\n", stopped(done)),
    };
    text.push_str(result.stdout.trim_end());
    if !result.stderr.trim().is_empty() {
        text.push_str("\n[stderr]\n");
        text.push_str(result.stderr.trim_end());
    }
    match result.outcome {
        Outcome::Exited(_) => Ok(text),
        _ => bail!("{text}"),
    }
}

/// `bytes` 可能只是文件开头，末尾被切断的字符不算错。
fn is_utf8_text(bytes: &[u8]) -> bool {
    !bytes.iter().take(8192).any(|byte| *byte == 0)
        && match std::str::from_utf8(bytes) {
            Ok(_) => true,
            Err(error) => error.error_len().is_none(),
        }
}

fn numbered(text: &str, offset: usize, limit: usize) -> String {
    let total = text.lines().count();
    if total == 0 {
        return "[empty file]".to_string();
    }
    let mut output = String::new();
    let mut last = offset.saturating_sub(1);
    for (index, line) in text.lines().enumerate().skip(offset - 1).take(limit) {
        if output.len() + line.len() > MAX_READ_OUTPUT && !output.is_empty() {
            break;
        }
        let line: String = line.chars().take(MAX_READ_OUTPUT / 4).collect();
        output.push_str(&format!("{}\t{line}\n", index + 1));
        last = index + 1;
    }
    if last < total || offset > 1 {
        output.push_str(&format!("[lines {offset}-{last} of {total}]"));
    }
    output
}

/// 模型给的总是 LF：匹配时不分 CRLF / LF，写回时沿用被替换处原来的换行，混用换行的文件也不串。
fn replace_text(text: &str, old: &str, new: &str, all: bool) -> Result<(String, usize)> {
    if old.is_empty() {
        bail!("`old_text` is empty; use `write` to create a file");
    }
    let (plain, offsets) = without_cr(text);
    let (old, _) = without_cr(old);
    let (new, _) = without_cr(new);
    if old == new {
        bail!("`old_text` and `new_text` are identical (line endings are kept as they are)");
    }
    let matches: Vec<usize> = plain.match_indices(&old).map(|(at, _)| at).collect();
    match matches.len() {
        0 => bail!("`old_text` was not found; read the file again"),
        count if count > 1 && !all => {
            bail!("`old_text` occurs {count} times; include more context or set `replace_all`")
        }
        _ => {}
    }
    let mut output = String::with_capacity(text.len());
    let mut copied = 0;
    for &at in &matches {
        let (start, end) = (offsets[at], offsets[at + old.len()]);
        output.push_str(&text[copied..start]);
        if uses_crlf(text, start) {
            output.push_str(&new.replace('\n', "\r\n"));
        } else {
            output.push_str(&new);
        }
        copied = end;
    }
    output.push_str(&text[copied..]);
    Ok((output, matches.len()))
}

/// CRLF 换成 LF，并记下每个字节在原文里的位置（多一项指向末尾）。
fn without_cr(text: &str) -> (String, Vec<usize>) {
    let mut plain = String::with_capacity(text.len());
    let mut offsets = Vec::with_capacity(text.len() + 1);
    let mut chars = text.char_indices().peekable();
    while let Some((at, mut c)) = chars.next() {
        if c == '\r' && chars.next_if(|(_, next)| *next == '\n').is_some() {
            c = '\n';
        }
        plain.push(c);
        offsets.extend(at..at + c.len_utf8());
    }
    offsets.push(text.len());
    (plain, offsets)
}

/// `at` 所在行的换行；最后一行没有换行，看上一行的。
fn uses_crlf(text: &str, at: usize) -> bool {
    let newline = text[at..].find('\n').map(|offset| at + offset);
    newline
        .or_else(|| text[..at].rfind('\n'))
        .is_some_and(|newline| text[..newline].ends_with('\r'))
}

struct Args<'a>(&'a Map<String, Value>);

impl<'a> Args<'a> {
    fn optional(&self, key: &str) -> Option<&'a str> {
        self.0
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
    }
    fn text(&self, key: &str) -> Result<&'a str> {
        self.0
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("`{key}` is required"))
    }
    fn number(&self, key: &str) -> Option<u64> {
        self.0.get(key).and_then(Value::as_u64)
    }
    fn flag(&self, key: &str) -> bool {
        self.0.get(key).and_then(Value::as_bool).unwrap_or(false)
    }
}

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
