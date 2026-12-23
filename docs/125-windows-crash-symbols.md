# 125 · Windows 崩溃栈还原

> 来源：issue #64 第 12 条。0.12.10 用户的 `crash.log` 里，Windows 崩溃栈除了一个 `aws_lc` 符号外全是 `<unknown>`，没法定位。

## 为什么是 `<unknown>`

Rust 在 Windows 上靠 PDB 解析函数名，而 PDB 不随安装包分发（`Cargo.toml` 的 `[profile.release] debug = 1` 会生成它，但它只留在构建机上）。用户机器上找不到 PDB，`std::backtrace` 就只能打 `<unknown>`。

PDB 必须与 exe 出自同一次链接，事后用同一份源码重编的对不上。所以只能在发版那一刻把它存下来。

## 现在的做法

1. **crash.log 多记一段「模块 + 偏移」**（`src-tauri/src/startup/crash_log.rs`，仅 Windows）。在原来的栈后面追加：

   ```
   module offsets (resolve with the release symbols zip):
     #000 cc-panes.exe+0x1a2b3c (ip=0x7ff6121a2b3c)
     #001 KERNELBASE.dll+0x2f1a0 (ip=0x7ffc0a12f1a0)
   ```

   偏移是相对模块加载基址的（RVA），与这次运行的地址随机化无关，可以拿去离线还原。

2. **发版附件 `cc-panes_<版本>_windows-<架构>-symbols.zip`**（`release.yml` 的 `Upload Windows debug symbols`）：主程序与各个附带程序的 exe 和 PDB。主程序缺 PDB 时发版直接失败。

只覆盖桌面主程序的 panic。daemon 的 panic 写在它自己的日志里，没有这段偏移。

## 怎么还原

先确认 crash.log 里的 `runtime: version=` 与下载的符号包是同一个版本、同一个架构，然后任选一种：

- **WinDbg**（推荐，微软官方工具）：

  ```
  windbg -z <解压目录>\cc-panes.exe
  .sympath+ <解压目录>
  .reload /f
  ln cc_panes+0x1a2b3c
  ```

  `ln` 后面的模块名是 exe 文件名去掉扩展名、`-` 换成 `_`。

- **llvm-symbolizer**：

  ```
  llvm-symbolizer --obj=<解压目录>\cc-panes.exe --relative-address 0x1a2b3c
  ```

> 这两种方法都还没在 Windows 上实际走通过（写这份文档时手边没有 Windows 机器）。第一次用的人请把实际可用的命令补回这里。

只有 `cc-panes.exe` 和本程序附带的几个 exe 能还原，系统 DLL 的帧要用微软的符号服务器（WinDbg 里 `.symfix`）。
