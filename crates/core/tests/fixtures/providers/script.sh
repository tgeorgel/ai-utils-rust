# Scriptable offline provider for run parity tests. Safe under `set -euo pipefail`.
#
# `stub_dir` comes from config (config keys reach a provider as shell or
# environment variables). Not `script_dir`: lib.sh `load_config` declares a
# local of that name, so a config line setting it would vanish with the call. Call N of ai_run (1-based, counted from the files
# already in calls/, so it survives one shell per call) records:
#   calls/N.prompt  the prompt, raw
#   calls/N.args    model, workdir and timeout, one per line
#   calls/N.runner  this provider's file name without .sh: which runner made
#                   the call when several are installed
#   calls/N.env     AI_WORKTREE, AI_MAIN_WORKDIR, AI_CONTAINER_PATH and
#                   AI_RUNNER as the call saw them, `NAME=value` or
#                   `NAME<unset>`, one per line
# then runs `stub_hook "$@"` when a case defines one (appended to this file),
# and plays responses/N:
#   rc=<n>
#   stderr=<text>   (optional)
#   limit=<epoch>   (optional; empty: no reset time) a usage limit, written to
#                   the err capture as `STUB-LIMIT <epoch>` for ai_usage_limit
#   <response text, to the end of the file>
# A missing responses/N is reported on stderr and returns 97.
ai_run() {
    local dir="${stub_dir:?stub_dir is not set}" n=1 resp line skip=2
    mkdir -p "$dir/calls"
    while [ -e "$dir/calls/$n.prompt" ]; do n=$((n + 1)); done
    printf '%s' "$1" > "$dir/calls/$n.prompt"
    printf '%s\n%s\n%s\n' "$2" "$3" "$4" > "$dir/calls/$n.args"
    local self="${BASH_SOURCE[0]##*/}"
    printf '%s\n' "${self%.sh}" > "$dir/calls/$n.runner"
    local v
    for v in AI_WORKTREE AI_MAIN_WORKDIR AI_CONTAINER_PATH AI_RUNNER; do
        if [ -n "${!v+x}" ]; then printf '%s=%s\n' "$v" "${!v}"; else printf '%s<unset>\n' "$v"; fi
    done > "$dir/calls/$n.env"
    if declare -F stub_hook >/dev/null; then stub_hook "$@"; fi
    resp="$dir/responses/$n"
    if [ ! -f "$resp" ]; then
        : > "$5"
        printf 'script.sh: no responses/%s\n' "$n" > "$6"
        return 97
    fi
    : > "$6"
    while :; do
        line=$(sed -n "${skip}p" "$resp")
        case "$line" in
            stderr=*) printf '%s\n' "${line#stderr=}" >> "$6" ;;
            limit=*) printf 'STUB-LIMIT %s\n' "${line#limit=}" >> "$6" ;;
            *) break ;;
        esac
        skip=$((skip + 1))
    done
    { printf 'STUB-RESULT\n'; tail -n "+$skip" "$resp"; } > "$5"
    return "$(sed -n '1s/^rc=//p' "$resp")"
}
ai_json_text() {
    if [ "$(head -n 1 "$1" 2>/dev/null)" = STUB-RESULT ]; then
        tail -n +2 "$1"
    fi
    return 0
}
ai_usage_table() { printf '## Token Usage\n\n| in | out |\n|----|-----|\n| 1 | 2 |\n' > "$2"; }
ai_is_auth_failure() { grep -q 'STUB-AUTH-FAIL' "$1" 2>/dev/null; }
ai_model_alias() { case "$1" in big) printf 'stub-large\n' ;; *) printf '%s\n' "$1" ;; esac; }
ai_preamble_extra() { printf 'extra for %s\n' "$(basename "$1")"; }
# Optional (not part of the contract): exit 0 when FILE holds a
# `STUB-LIMIT` line, printing its epoch (nothing for `STUB-LIMIT ` or `-`).
ai_usage_limit() {
    local l
    l=$(grep -m 1 '^STUB-LIMIT' "$1" 2>/dev/null) || return 1
    l=${l#STUB-LIMIT}
    l=${l# }
    [ "$l" = - ] || printf '%s\n' "$l"
}
