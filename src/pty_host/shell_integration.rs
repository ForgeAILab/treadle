use anyhow::{Context, Result};
use portable_pty::CommandBuilder;
use std::path::Path;

pub fn configure(
    cmd: &mut CommandBuilder,
    program: &str,
    args: &[String],
    env: &[(String, String)],
) -> Result<bool> {
    let name = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if !matches!(name, "sh" | "bash" | "zsh" | "fish" | "nu" | "elvish")
        || args.iter().any(|arg| {
            arg == "--command"
                || (arg.starts_with('-') && !arg.starts_with("--") && arg.contains('c'))
        })
    {
        return Ok(false);
    }
    if !matches!(name, "zsh" | "bash" | "fish") {
        return Ok(true);
    }
    let value = |key: &str| {
        env.iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    // Apple's Bash ignores ENV even in POSIX mode. Keep its normal startup
    // files and mark prompts directly; the group watcher covers replaced hooks.
    if cfg!(target_os = "macos") && program == "/bin/bash" {
        let existing = value("PROMPT_COMMAND")
            .filter(|value| !value.trim().is_empty())
            .map(|value| format!("{value}\n"))
            .unwrap_or_default();
        cmd.env("PROMPT_COMMAND", format!(
            "__treadle_prompt_status=$?; (exit \"$__treadle_prompt_status\"); {existing}builtin printf '\\033]133;A\\007'; (exit \"$__treadle_prompt_status\")"
        ));
        return Ok(true);
    }
    let resources =
        ghostty_vt::shell_integration::resources_dir().context("shell integration resources")?;
    cmd.env("GHOSTTY_RESOURCES_DIR", &resources);
    cmd.env("GHOSTTY_SHELL_FEATURES", "");
    match name {
        "zsh" => {
            if let Some(original) = value("ZDOTDIR") {
                cmd.env("GHOSTTY_ZSH_ZDOTDIR", original);
            }
            cmd.env("ZDOTDIR", resources.join("shell-integration/zsh"));
        }
        "bash" => {
            if let Some(original) = value("ENV") {
                cmd.env("GHOSTTY_BASH_ENV", original);
            }
            cmd.env("ENV", resources.join("shell-integration/bash/ghostty.bash"));
            cmd.env("GHOSTTY_BASH_INJECT", format!("1 {}", args.join(" ")));
            cmd.arg("--posix");
        }
        "fish" => {
            cmd.env(
                "XDG_DATA_DIRS",
                format!(
                    "{}:{}",
                    resources.join("shell-integration").display(),
                    value("XDG_DATA_DIRS").unwrap_or("/usr/local/share:/usr/share")
                ),
            );
        }
        _ => unreachable!(),
    }
    Ok(true)
}
