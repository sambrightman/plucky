//! `plucky init bash`: what the shell needs to run at startup.

/// The marks are the OSC 133 ones that iTerm2, kitty, WezTerm and others
/// already understand, so they are harmless (or useful) when they reach the
/// real terminal.
///
/// - `PROMPT_COMMAND` reports the last exit status (D), the directory (OSC 7)
///   and the start of the prompt (A). It is inline, not a function, so that
///   a child shell which inherits an exported `PROMPT_COMMAND` but not our
///   functions still works. It ends by putting `$?` back for whatever else
///   is in `PROMPT_COMMAND`: with a function where we have one (no fork),
///   with a subshell in such a child.
/// - `PS1` ends with B, where typing starts. `PS0` sends C, just before the
///   command runs.
const BASH: &str = r#"# plucky shell integration for bash; use: eval "$(plucky init bash)"
# Needs bash 4.4 (for PS0); on anything older this does nothing.
if [[ -n ${PLUCKY_SOCK-} && $- == *i* ]] &&
    (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then
    __plucky_mark='__plucky_s=$?; printf "\e]133;D;%s\a\e]7;file://%s%s\a\e]133;A\a" "$__plucky_s" "${HOSTNAME-}" "${PWD//%/%25}"; if declare -F __plucky_r >/dev/null; then __plucky_r; else (exit "$__plucky_s"); fi'
    __plucky_r() { return "$__plucky_s"; }
    if [[ ${PROMPT_COMMAND[*]-} != *'133;A'* ]]; then
        if [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == 'declare -a'* ]]; then
            PROMPT_COMMAND=("$__plucky_mark" "${PROMPT_COMMAND[@]}")
        else
            PROMPT_COMMAND=$__plucky_mark${PROMPT_COMMAND:+;$PROMPT_COMMAND}
        fi
    fi
    unset __plucky_mark
    [[ $PS1 == *'133;B'* ]] || PS1=$PS1'\[\e]133;B\a\]'
    [[ ${PS0-} == *'133;C'* ]] || PS0='\e]133;C\a'${PS0-}
    __plucky_pick() {
        local out
        out=$(@PLUCKY@ pick "$@") || return 0
        [[ -n $out ]] || return 0
        READLINE_LINE=${READLINE_LINE:0:READLINE_POINT}$out${READLINE_LINE:READLINE_POINT}
        READLINE_POINT=$((READLINE_POINT + ${#out}))
    }
    bind -x '"'"${PLUCKY_KEY:-\\e;}"'": __plucky_pick'
fi
"#;

pub fn bash() -> String {
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(str::to_string))
        .unwrap_or_else(|| "plucky".into());
    BASH.replace("@PLUCKY@", &shell_quote(&exe))
}

/// Quote `s` for the shell if it needs it. A leading `~/` is left outside the
/// quotes so that it still expands.
pub fn shell_quote(s: &str) -> String {
    let safe = |c: char| c.is_alphanumeric() || "_@%+=:,./-".contains(c);
    if !s.is_empty() && s.chars().all(safe) {
        return s.to_string();
    }
    let (head, rest) = match s.strip_prefix("~/") {
        Some(rest) => ("~/", rest),
        None => ("", s),
    };
    if !rest.is_empty() && rest.chars().all(safe) {
        return s.to_string();
    }
    format!("{head}'{}'", rest.replace('\'', "'\\''"))
}

