use codex_protocol::exec_output::ExecToolCallOutput;

use crate::SandboxType;

/// We don't have a fully deterministic way to tell if our command failed
/// because of the sandbox - a command in the user's zshrc file might hit an
/// error, but the command itself might fail or succeed for other reasons.
/// For now, we conservatively check for well known command failure exit codes and
/// also look for common sandbox denial keywords in the command output.
///
/// This predicate is intentionally side-effect free. Callers that handle a
/// denial should record it where the relevant audit context is available.
pub fn is_likely_sandbox_denied(
    sandbox_type: SandboxType,
    exec_output: &ExecToolCallOutput,
) -> bool {
    if sandbox_type == SandboxType::None || exec_output.exit_code == 0 {
        return false;
    }

    if is_likely_executor_managed_sandbox_denied(exec_output) {
        return true;
    }

    const QUICK_REJECT_EXIT_CODES: [i32; 3] = [2, 126, 127];
    if QUICK_REJECT_EXIT_CODES.contains(&exec_output.exit_code) {
        return false;
    }

    #[cfg(unix)]
    {
        const EXIT_CODE_SIGNAL_BASE: i32 = 128;
        const SIGSYS_CODE: i32 = libc::SIGSYS;
        if sandbox_type == SandboxType::LinuxSeccomp
            && exec_output.exit_code == EXIT_CODE_SIGNAL_BASE + SIGSYS_CODE
        {
            return true;
        }
    }

    false
}

/// Detect executor-managed sandbox denials when its concrete backend is unknown.
pub fn is_likely_executor_managed_sandbox_denied(exec_output: &ExecToolCallOutput) -> bool {
    if exec_output.exit_code == 0 {
        return false;
    }

    // 已知误判（Windows /diff，已复现，尚未修复）：这里仅根据文本猜测沙箱拒绝，
    // 不能证明操作系统真的拒绝了命令。下面会同时扫描 stderr、stdout 和合并输出，
    // 因此文件正文、命令回显等普通内容也可能命中；单独的 denied 不在关键词表中，
    // 但 permission denied 或 sandbox 会命中，且匹配不区分大小写。
    //
    // /diff 为展示未跟踪文件，会执行 git diff --no-index -- NUL <文件>，
    // 即比较空设备和新文件。--no-index 隐含 --exit-code，正常发现差异也会返回 1。
    // 如果新文件正文包含 permission denied，Git 会把它作为新增行写入 stdout；
    // 本函数看到非零退出码和关键词便返回 true，把正常 diff 误当成沙箱拒绝。
    // stderr 中的 LF/CRLF 转换警告只是 Git 提示，不是这次误判的权限错误证据。
    //
    // 在已复现的 Windows 执行路径中，core 的 finalize_exec_result 会据此构造
    // SandboxErr::Denied，app-server 的 command/exec 再把它变成 -32603 接口错误。
    // 因而 TUI 的 run_git_capture_diff 尚未拿到原始结果，就已经报错；它本来允许
    // Git 返回 0 或 1。这里不能直接把所有命令的退出码 1 当成成功，因为其他命令
    // 以及某些 Git 读取失败也会返回 1；也不能删掉 --no-index，否则会破坏新文件比较。
    //
    // 复现时应让后端实际使用 Windows 工作区沙箱，并用 --no-daemon 启动本地构建。
    // 外层 is_likely_sandbox_denied 在 SandboxType::None 时会直接跳过本检测；
    // 当前 TUI 的 /diff 不传 sandbox_policy 或 permission_profile，独立 command/exec
    // 使用后端默认权限，因此只在会话内切换 /permissions 不保证能复现。
    // 共享 daemon 的版本和启动配置也可能与本地 CLI 不同，不能仅凭界面权限判断。
    //
    // 后续修复需区分“文本推测”与明确的沙箱拒绝，考虑让 command/exec 保留原始
    // 退出码和输出供调用者判断，同时保留真实启动失败、超时和权限限制的处理。
    // 此处仅记录原因，不改变检测行为；应验证含关键词的正常 diff 和真实读取失败。
    const SANDBOX_DENIED_KEYWORDS: [&str; 7] = [
        "operation not permitted",
        "permission denied",
        "read-only file system",
        "seccomp",
        "sandbox",
        "landlock",
        "failed to write file",
    ];

    [
        &exec_output.stderr.text,
        &exec_output.stdout.text,
        &exec_output.aggregated_output.text,
    ]
    .into_iter()
    .any(|section| {
        let lower = section.to_lowercase();
        SANDBOX_DENIED_KEYWORDS
            .iter()
            .any(|needle| lower.contains(needle))
    })
}
