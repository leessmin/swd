use std::env;

use clap::{Arg, ArgAction, Command, CommandFactory};

use crate::Cli;

pub fn command() -> Command {
    let mut command = Cli::command();
    if !chinese_help() {
        return command;
    }

    command = with_help_flag(command)
        .about("在当前终端和浏览器中访问同一个后台终端会话")
        .help_template(
            "{about-section}用法：{usage}\n\n命令：\n{subcommands}\n\n选项：\n{options}{after-help}",
        )
        .after_help(
            "新建会话默认使用随机生成的 5 位小写字母作为名称；用 -n/--name NAME 指定名称。\n用 ls（或 -ls）列出会话，用 -r NAME 恢复会话。\n设置 SWD_LANG=en 可查看英文帮助。",
        )
        .disable_version_flag(true)
        .arg(Arg::new("version").short('V').long("version").action(ArgAction::Version).help("显示版本"))
        .mut_subcommand("new", |cmd| {
            with_help(cmd, "创建会话并接入当前终端（默认命令）", true)
                .mut_arg("name", |arg| arg.help("会话名称（默认随机生成 5 位小写字母）"))
                .mut_arg("bind", |arg| {
                    arg.help("IPv4 监听地址：'#' 表示 127.0.0.1，'*' 表示 0.0.0.0（默认）")
                })
                .mut_arg("port", |arg| arg.help("网页端口（0 表示自动选择可用端口）"))
                .mut_arg("detach", |arg| arg.help("打印会话信息后直接返回"))
                .mut_arg("program", |arg| {
                    arg.help("要运行的程序及其参数，省略时启动默认 Shell")
                })
        })
        .mut_subcommand("ls", |cmd| with_help(cmd, "列出运行中的会话", false))
        .mut_subcommand("attach", |cmd| {
            with_session_help(cmd, "恢复会话；已占用时加 -f 强制接管")
                .mut_arg("force", |arg| arg.help("强制接管已连接的会话"))
        })
        .mut_subcommand("link", |cmd| {
            with_session_help(cmd, "打印运行中会话的网页链接")
        })
        .mut_subcommand("stop", |cmd| {
            with_session_help(cmd, "结束会话并关闭对应的网页服务")
        });

    command.build();
    let help_about = "显示本帮助或指定命令的帮助";
    command.mut_subcommand("help", |cmd| {
        cmd.about(help_about)
            .help_template("{about-section}用法：{usage}\n\n命令：\n{subcommands}")
            .mut_subcommand("help", |sub| sub.about(help_about))
    })
}

fn with_help(command: Command, about: &'static str, positionals: bool) -> Command {
    let template = if positionals {
        "{about-section}用法：{usage}\n\n参数：\n{positionals}\n\n选项：\n{options}"
    } else {
        "{about-section}用法：{usage}\n\n选项：\n{options}"
    };
    with_help_flag(command.about(about).help_template(template))
}

fn with_help_flag(command: Command) -> Command {
    command.disable_help_flag(true).arg(
        Arg::new("help")
            .short('h')
            .long("help")
            .action(ArgAction::Help)
            .help("显示帮助"),
    )
}

fn with_session_help(command: Command, about: &'static str) -> Command {
    with_help(command, about, true).mut_arg("session", |arg| arg.help("会话名称或完整 ID"))
}

fn chinese_help() -> bool {
    let locale = ["SWD_LANG", "WEB_SSH_LANG", "LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| env::var(key).ok())
        .find(|value| !value.is_empty());
    locale
        .as_deref()
        .and_then(|value| value.split(['_', '-', '.', '@']).next())
        .is_some_and(|language| language.eq_ignore_ascii_case("zh"))
}
