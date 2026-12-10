# Offline stub provider (after reference/ai-utils/tests/test_propose.sh, without jq).
# Config keys arrive as shell variables (sourced, not exported): stub_rc sets ai_run's status.
ai_run() {
    printf '{"result":"%s","model":"%s","workdir":"%s","timeout":"%s"}\n' "$1" "$2" "$3" "$4" > "$5"
    printf 'stub warning\n' > "$6"
    return "${stub_rc:-0}"
}
ai_json_text() { sed -n 's/.*"result":"\([^"]*\)".*/\1/p' "$1" 2>/dev/null; }
ai_usage_table() { printf '## Token Usage\n\n| in | out |\n|----|-----|\n| 1 | 2 |\n' > "$2"; }
ai_is_auth_failure() { grep -q 'STUB-AUTH-FAIL' "$1" 2>/dev/null; }
ai_model_alias() { case "$1" in big) printf 'stub-large\n' ;; *) printf '%s\n' "$1" ;; esac; }
ai_preamble_extra() { printf 'extra for %s; model=%s\n\n' "$(basename "$1")" "${default_model:-unset}"; }
