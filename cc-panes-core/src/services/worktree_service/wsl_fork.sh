# 在发行版内建分叉 worktree。变量赋值由 wsl_fork.rs 放在最前面，整段经 stdin 喂给 `bash -l -s`。
# 约定：结果只看带 $ccp_mark 前缀的行；任何失败都在退出 trap 里撤掉已建的 worktree 和分支。

ccp_emit() {
  local value=${2//$'\n'/ }
  printf '%s%s=%s\n' "$ccp_mark" "$1" "${value//$'\r'/ }" >&3
}

ccp_fail() {
  ccp_status=$1
  ccp_detail=$2
  exit 1
}

# 所有步骤共用一个截止时间，超时由发行版自己发现并回滚（宿主杀 wsl.exe 时来不及）。
ccp_run() {
  local left=$((ccp_deadline - SECONDS))
  [ "$left" -gt 0 ] || return 124
  if command -v timeout >/dev/null 2>&1; then
    timeout -k 5 "$left" "$@" 2>"$ccp_tmp/err" 3>&-
  else
    "$@" 2>"$ccp_tmp/err" 3>&-
  fi
}

ccp_git() { ccp_run git "$@"; }

ccp_stderr() { tail -n 8 "$ccp_tmp/err" 2>/dev/null; }

# $1 = 退出码，$2 = 非超时时的状态，$3 = 说明（缺省取 stderr）
ccp_check() {
  [ "$1" -ne 0 ] || return 0
  case $1 in
    124 | 137) ccp_fail TIMEOUT "$(ccp_stderr)" ;;
  esac
  ccp_fail "$2" "${3:-$(ccp_stderr)}"
}

ccp_rollback() {
  local left=
  ccp_deadline=$((SECONDS + 45))
  if [ "$ccp_adding" = 1 ]; then
    # 双 --force：被中断的 worktree add 会留下 locked 标记。绝不 prune，那会误删别处建的 worktree 登记。
    if [ -e "$ccp_target" ]; then
      ccp_git -C "$ccp_root" worktree remove --force --force -- "$ccp_target" >/dev/null ||
        rm -rf -- "$ccp_target"
      [ ! -e "$ccp_target" ] || left=$ccp_target
    fi
    if ccp_git -C "$ccp_root" show-ref --verify --quiet "refs/heads/$ccp_branch"; then
      ccp_git -C "$ccp_root" branch -D -- "$ccp_branch" >/dev/null ||
        left="${left:+$left, }$ccp_branch"
    fi
  fi
  [ "$ccp_new_container" = 0 ] || rmdir -- "$ccp_container" 2>/dev/null
  [ -z "$left" ] || ccp_emit leftover "$left"
}

ccp_finish() {
  trap - EXIT
  trap '' HUP INT TERM
  if [ "$ccp_status" != OK ]; then
    ccp_rollback
    ccp_emit detail "$ccp_detail"
    ccp_emit status "$ccp_status"
  fi
  [ -z "$ccp_tmp" ] || rm -rf -- "$ccp_tmp"
}

ccp_each_untracked() {
  local rel
  while IFS= read -r -d '' rel; do
    "$1" "$rel"
  done <"$ccp_tmp/untracked"
}

ccp_require_regular() {
  if [ -L "$ccp_root/$1" ] || [ ! -f "$ccp_root/$1" ]; then
    ccp_fail UNSUPPORTED_FILE "$1"
  fi
}

ccp_copy() {
  local dir=$ccp_target rest=$1
  while [ "$rest" != "${rest#*/}" ]; do
    dir=$dir/${rest%%/*}
    rest=${rest#*/}
    [ ! -L "$dir" ] || ccp_fail FAILED "Fork destination contains a symbolic link: $1"
  done
  [ ! -L "$ccp_target/$1" ] || ccp_fail FAILED "Fork destination is a symbolic link: $1"
  if [ ! -d "$dir" ]; then
    ccp_run mkdir -p -- "$dir"
    ccp_check $? FAILED
  fi
  ccp_run cp -- "$ccp_root/$1" "$ccp_target/$1"
  ccp_check $? FAILED
}

# 只读检查：到这里为止不改任何东西。
ccp_inspect() {
  local rc detail
  case $ccp_cwd in
    '~' | '~/') ccp_cwd=$HOME ;;
    '~/'*) ccp_cwd=$HOME/${ccp_cwd#??} ;;
  esac
  cd -- "$ccp_cwd" 2>/dev/null || ccp_fail CWD_MISSING "$ccp_cwd"
  command -v git >/dev/null 2>&1 || ccp_fail GIT_MISSING ""

  ccp_root=$(LC_ALL=C ccp_git rev-parse --show-toplevel)
  rc=$?
  if [ "$rc" -ne 0 ]; then
    detail=$(ccp_stderr)
    case $detail in
      *'not a git repository'*) ccp_check "$rc" NOT_GIT_REPO "$detail" ;;
    esac
    ccp_check "$rc" FAILED "$detail"
  fi
  ccp_prefix=$(ccp_git rev-parse --show-prefix)
  ccp_check $? FAILED
  case $ccp_root$ccp_prefix in
    *$'\n'*) ccp_fail FAILED "Repository path contains a line break" ;;
  esac
  ccp_head=$(ccp_git rev-parse --verify --quiet 'HEAD^{commit}')
  ccp_check $? NO_COMMIT "$ccp_root"

  # 前缀写死、关颜色：用户的 diff.noprefix / color.diff=always 会让补丁无法应用。
  ccp_git -C "$ccp_root" diff --binary --no-color --no-ext-diff --no-textconv \
    --submodule=short --src-prefix=a/ --dst-prefix=b/ HEAD -- >"$ccp_tmp/patch"
  ccp_check $? FAILED
  ccp_git -C "$ccp_root" ls-files --others --exclude-standard -z >"$ccp_tmp/untracked"
  ccp_check $? FAILED
  ccp_each_untracked ccp_require_regular

  local parent=${ccp_root%/*}
  [ -n "${ccp_root##*/}" ] || ccp_fail FAILED "Repository has no parent directory"
  ccp_container=$parent/${ccp_root##*/}-worktrees
  ccp_target=$ccp_container/$ccp_name
  [ ! -L "$ccp_container" ] || ccp_fail FAILED "Worktree container must not be a symlink"
  if [ -e "$ccp_target" ] || [ -L "$ccp_target" ]; then
    ccp_fail TARGET_EXISTS "$ccp_target"
  fi
  if ccp_git -C "$ccp_root" show-ref --verify --quiet "refs/heads/$ccp_branch"; then
    ccp_fail BRANCH_EXISTS "$ccp_branch"
  fi
}

ccp_create() {
  if [ ! -d "$ccp_container" ]; then
    ccp_run mkdir -- "$ccp_container"
    ccp_check $? FAILED
    ccp_new_container=1
  fi
  ccp_adding=1
  GIT_LFS_SKIP_SMUDGE=1 ccp_git -C "$ccp_root" worktree add -b "$ccp_branch" \
    -- "$ccp_target" "$ccp_head" >/dev/null
  ccp_check $? FAILED
  if [ -s "$ccp_tmp/patch" ]; then
    ccp_git -C "$ccp_target" apply --binary --whitespace=nowarn -- "$ccp_tmp/patch" >/dev/null
    ccp_check $? FAILED
  fi
  ccp_each_untracked ccp_copy
  ccp_prefix=${ccp_prefix%/}
  ccp_cwd=$ccp_target${ccp_prefix:+/$ccp_prefix}
  [ -d "$ccp_cwd" ] || ccp_fail FAILED "Fork working directory was not copied"
}

ccp_main() {
  set +eu
  SECONDS=0
  ccp_status=FAILED ccp_detail= ccp_tmp= ccp_root= ccp_target= ccp_container=
  ccp_adding=0 ccp_new_container=0
  # 结果走单独的 fd：信号打断 `git … >/dev/null` 时，退出 trap 里的 stdout 仍指向 /dev/null。
  exec 3>&1
  unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR
  # 不让 diff 顺手刷新源仓库的 index。
  export GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0
  trap ccp_finish EXIT
  trap 'ccp_fail FAILED "Interrupted by a signal"' HUP INT TERM
  # 宿主已断开时让 printf 报错走回滚，而不是被 SIGPIPE 直接杀掉。
  trap '' PIPE
  ccp_tmp=$(mktemp -d "${TMPDIR:-/tmp}/ccpanes-fork.XXXXXX") ||
    ccp_fail FAILED "Cannot create a temporary directory"
  ccp_inspect
  ccp_create
  printf '%scwd=%s\n%sstatus=OK\n' "$ccp_mark" "$ccp_cwd" "$ccp_mark" >&3 ||
    ccp_fail FAILED "Cannot report the created worktree"
  ccp_status=OK
  exit 0
}

# 先整段读完再执行，且不给子命令留 stdin：否则 git / hook 会吃掉后面的脚本。
ccp_main </dev/null
