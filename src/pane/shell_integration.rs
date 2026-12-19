//! Shell integration for the pinned prompt: zsh, bash and fish are started so
//! they mark each prompt and command with OSC 133, and report the command line
//! with OSC 633;E. The user's own startup files still run first, unchanged.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use portable_pty::CommandBuilder;

const ZSHENV: &str = r#"# installed by kerdr; rewritten on every start
# Puts ZDOTDIR back, loads the user's .zshenv, then marks prompts and commands.
if [[ -n "${KERDR_ZSH_ZDOTDIR+x}" ]]; then
    ZDOTDIR=$KERDR_ZSH_ZDOTDIR
    unset KERDR_ZSH_ZDOTDIR
else
    unset ZDOTDIR
fi
{
    [[ -f "${ZDOTDIR:-$HOME}/.zshenv" ]] && builtin source -- "${ZDOTDIR:-$HOME}/.zshenv"
} always {
    if [[ -o interactive ]]; then
        __kerdr_precmd() {
            local ret=$?
            if [[ -n "${__kerdr_running-}" ]]; then
                builtin printf '\e]133;D;%s\a' "$ret"
                builtin unset __kerdr_running
            fi
            builtin printf '\e]133;A\a'
        }
        __kerdr_preexec() {
            __kerdr_running=1
            builtin printf '\e]633;E;%s\a\e]133;C\a' "${1//[[:cntrl:]]/ }"
        }
        builtin autoload -Uz add-zsh-hook
        add-zsh-hook precmd __kerdr_precmd
        add-zsh-hook preexec __kerdr_preexec
    fi
}
"#;

const BASHRC: &str = r#"# installed by kerdr; rewritten on every start
# Loads the usual interactive startup files, then marks prompts and commands.
if [[ -f /etc/bash.bashrc ]]; then builtin source /etc/bash.bashrc; fi
if [[ -f ~/.bashrc ]]; then builtin source ~/.bashrc; fi
# Commands are marked through PS0, which arrived in bash 4.4; older bash goes unmarked.
if (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then
    __kerdr_precmd() {
        local ret=$?
        __kerdr_histcmd=$HISTCMD
        builtin printf '\e]133;D;%s\a\e]133;A\a' "$ret"
        # Hands the status on to the rest of PROMPT_COMMAND; PIPESTATUS cannot be.
        return "$ret"
    }
    __kerdr_preexec() {
        # A line kept out of history leaves HISTCMD alone; history 1 would name an older one.
        if [[ "$HISTCMD" != "${__kerdr_histcmd-}" ]]; then
            local command
            command=$(HISTTIMEFORMAT= builtin history 1)
            command=${command#*[0-9][* ] }
            builtin printf '\e]633;E;%s\a' "${command//[[:cntrl:]]/ }"
        fi
        builtin printf '\e]133;C\a'
    }
    PROMPT_COMMAND="__kerdr_precmd${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
    PS0="${PS0-}\$(__kerdr_preexec)"
fi
"#;

const FISH: &str = r#"# installed by kerdr; rewritten on every start
# Takes itself back off XDG_DATA_DIRS, then marks prompts and commands.
if set -q KERDR_FISH_DATA_DIR
    set --global --export --path XDG_DATA_DIRS $XDG_DATA_DIRS
    if set --local index (contains --index -- "$KERDR_FISH_DATA_DIR" $XDG_DATA_DIRS)
        set --erase --global XDG_DATA_DIRS[$index]
    end
    if test (count $XDG_DATA_DIRS) -eq 0
        set --erase --global XDG_DATA_DIRS
    end
    set --erase KERDR_FISH_DATA_DIR
end
status is-interactive; or exit 0
function __kerdr_prompt_start --on-event fish_prompt
    printf '\e]133;A\a'
end
function __kerdr_preexec --on-event fish_preexec
    printf '\e]633;E;%s\a\e]133;C\a' (string replace --all --regex '[[:cntrl:]]' ' ' -- $argv[1])
end
function __kerdr_postexec --on-event fish_postexec
    printf '\e]133;D;%s\a' $status
end
"#;

/// Directory holding the integration scripts, under Herdr's state directory.
fn integration_dir() -> PathBuf {
    crate::config::state_dir().join("shell-integration")
}

fn write_if_changed(path: &Path, contents: &str) -> io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|current| current == contents) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, contents)
}

fn shell_name(shell: &str) -> &str {
    shell.rsplit('/').next().unwrap_or(shell)
}

/// Prepares `cmd` so the shell it starts reports prompt marks. Shells kerdr
/// cannot integrate with, and login bash, start exactly as before.
pub(super) fn apply(cmd: &mut CommandBuilder, shell: &str, login: bool) {
    let dir = integration_dir();
    let result = match shell_name(shell) {
        "zsh" => apply_zsh(cmd, &dir),
        "bash" if !login && !cmd.is_default_prog() => apply_bash(cmd, &dir),
        "fish" => apply_fish(cmd, &dir),
        _ => Ok(()),
    };
    if let Err(err) = result {
        tracing::warn!(err = %err, shell, "shell integration unavailable; pinned prompt is off for this pane");
    }
}

fn apply_zsh(cmd: &mut CommandBuilder, dir: &Path) -> io::Result<()> {
    let zdotdir = dir.join("zsh");
    write_if_changed(&zdotdir.join(".zshenv"), ZSHENV)?;
    let original = cmd
        .get_env("ZDOTDIR")
        .map(ToOwned::to_owned)
        .or_else(|| std::env::var_os("ZDOTDIR"));
    if let Some(original) = original {
        cmd.env("KERDR_ZSH_ZDOTDIR", original);
    }
    cmd.env("ZDOTDIR", zdotdir);
    Ok(())
}

fn apply_bash(cmd: &mut CommandBuilder, dir: &Path) -> io::Result<()> {
    let rcfile = dir.join("bash").join("kerdr.bash");
    write_if_changed(&rcfile, BASHRC)?;
    cmd.args([OsString::from("--rcfile"), rcfile.into_os_string()]);
    Ok(())
}

fn apply_fish(cmd: &mut CommandBuilder, dir: &Path) -> io::Result<()> {
    let data_dir = dir.join("fish");
    write_if_changed(
        &data_dir
            .join("fish")
            .join("vendor_conf.d")
            .join("kerdr-shell-integration.fish"),
        FISH,
    )?;
    let existing = cmd
        .get_env("XDG_DATA_DIRS")
        .map(ToOwned::to_owned)
        .or_else(|| std::env::var_os("XDG_DATA_DIRS"))
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| OsString::from("/usr/local/share:/usr/share"));
    let mut data_dirs = data_dir.clone().into_os_string();
    data_dirs.push(":");
    data_dirs.push(existing);
    cmd.env("KERDR_FISH_DATA_DIR", data_dir);
    cmd.env("XDG_DATA_DIRS", data_dirs);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shells_are_recognised_by_their_file_name() {
        assert_eq!(shell_name("/usr/bin/zsh"), "zsh");
        assert_eq!(shell_name("fish"), "fish");
    }

    #[test]
    fn scripts_emit_every_mark_the_pinned_prompt_reads() {
        for script in [ZSHENV, BASHRC, FISH] {
            for mark in ["133;A", "133;C", "133;D", "633;E"] {
                assert!(script.contains(mark), "{mark} missing");
            }
        }
    }

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kerdr-shell-integration-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn find_shell(name: &str) -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
    }

    /// Runs the shell `cmd` was prepared for as an interactive shell reading
    /// `input`, with `home` as its home, and returns everything it printed.
    fn run_interactive(cmd: &CommandBuilder, home: &Path, input: &str) -> String {
        use std::io::Write;

        let argv = cmd.get_argv();
        let mut child = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .arg("-i")
            .env_clear()
            .env("HOME", home)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("TERM", "dumb")
            .envs(cmd.iter_extra_env_as_str())
            .current_dir(home)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let mut printed = String::from_utf8_lossy(&output.stdout).into_owned();
        printed.push_str(&String::from_utf8_lossy(&output.stderr));
        printed
    }

    /// Whether `bash` is 4.4 or later, the first with PS0; macOS still ships 3.2.
    fn bash_has_ps0(bash: &Path) -> bool {
        std::process::Command::new(bash)
            .args([
                "-c",
                "(( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404 ))",
            ])
            .status()
            .unwrap()
            .success()
    }

    #[test]
    fn bash_marks_commands_and_hands_the_status_on() {
        let Some(bash) = find_shell("bash") else {
            eprintln!("skipping: bash is not installed");
            return;
        };
        let dir = scratch_dir("bash");
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join(".bashrc"),
            "HISTCONTROL=ignorespace\n\
             __user_status() { echo \"user-status=$?\"; }\n\
             PROMPT_COMMAND=__user_status\n",
        )
        .unwrap();
        let has_ps0 = bash_has_ps0(&bash);
        let mut cmd = CommandBuilder::new(bash);
        apply_bash(&mut cmd, &dir.join("integration")).unwrap();

        let printed = run_interactive(&cmd, &home, "false\n echo secret\nexit\n");
        std::fs::remove_dir_all(&dir).ok();

        assert!(printed.contains("user-status=1"), "{printed:?}");
        if !has_ps0 {
            assert!(!printed.contains("\x1b]133;"), "{printed:?}");
            return;
        }
        assert!(printed.contains("\x1b]633;E;false\x07"), "{printed:?}");
        assert!(printed.contains("\x1b]133;D;1\x07"), "{printed:?}");
        assert_eq!(
            printed.matches("\x1b]633;E;").count(),
            2,
            "the line kept out of history must not be named: {printed:?}"
        );
    }

    #[test]
    fn zsh_marks_commands_and_puts_zdotdir_back() {
        let Some(zsh) = find_shell("zsh") else {
            eprintln!("skipping: zsh is not installed");
            return;
        };
        let dir = scratch_dir("zsh");
        let home = dir.join("home");
        let user_zdotdir = dir.join("user-zdotdir");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&user_zdotdir).unwrap();
        std::fs::write(user_zdotdir.join(".zshrc"), "").unwrap();
        let mut cmd = CommandBuilder::new(zsh);
        cmd.env("ZDOTDIR", &user_zdotdir);
        apply_zsh(&mut cmd, &dir.join("integration")).unwrap();

        let printed = run_interactive(&cmd, &home, "false\necho \"zdotdir=$ZDOTDIR\"\nexit\n");
        std::fs::remove_dir_all(&dir).ok();

        assert!(printed.contains("\x1b]633;E;false\x07"), "{printed:?}");
        assert!(printed.contains("\x1b]133;D;1\x07"), "{printed:?}");
        assert!(
            printed.contains(&format!("zdotdir={}\n", user_zdotdir.display())),
            "{printed:?}"
        );
    }

    #[test]
    fn fish_marks_commands_and_puts_xdg_data_dirs_back() {
        let Some(fish) = find_shell("fish") else {
            eprintln!("skipping: fish is not installed");
            return;
        };
        let dir = scratch_dir("fish");
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut cmd = CommandBuilder::new(fish);
        cmd.env("XDG_DATA_DIRS", "/usr/local/share:/usr/share");
        apply_fish(&mut cmd, &dir.join("integration")).unwrap();

        let printed = run_interactive(
            &cmd,
            &home,
            "false\necho \"data-dirs=$XDG_DATA_DIRS\"\nexit\n",
        );
        std::fs::remove_dir_all(&dir).ok();

        assert!(printed.contains("\x1b]633;E;false\x07"), "{printed:?}");
        assert!(printed.contains("\x1b]133;D;1\x07"), "{printed:?}");
        assert!(
            printed.contains("data-dirs=/usr/local/share:/usr/share\n"),
            "{printed:?}"
        );
    }
}
