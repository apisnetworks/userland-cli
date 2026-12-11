# bash completion for ApisCP: cpcmd and beacon              -*- shell-script -*-
#
# This file only ferries readline's state to the cpcmd-autocomplete broker
# and its answer back: one fork+exec per TAB, no word-splitting or filtering
# in bash.  The broker answers from a cached index of the API, so the panel
# is never contacted while you type.
#
# Install as /usr/share/bash-completion/completions/cpcmd, with links named
# beacon and cpcmd-autocomplete beside it (each is loaded on first use of
# that command).  For one user, "cpcmd-autocomplete install" adds it to
# their bash startup files; by hand that is:
#   eval "$(cpcmd-autocomplete bash)"

_cpcmd_autocomplete() {
    local -a reply
    COMPREPLY=()

    # Reply format: "<hint count> <flags>", the hint lines, then the candidates.
    mapfile -t reply < <("${CPCMD_AUTOCOMPLETE_BIN:-cpcmd-autocomplete}" complete \
        "$1" "${COMP_LINE:0:COMP_POINT}" "${COMP_TYPE:-9}" "$COMP_WORDBREAKS" \
        "${COLUMNS:-80}" 2>/dev/null)
    ((${#reply[@]})) || return 0

    local nhints=${reply[0]%% *} flags=${reply[0]#* }
    [[ -n $nhints && $nhints != *[!0-9]* ]] || return 0
    [[ $flags == *n* ]] && compopt -o nospace

    COMPREPLY=("${reply[@]:nhints+1}")
    if ((nhints > 0 && ${#COMPREPLY[@]} == 0)); then
        _cpcmd_autocomplete_hint "${reply[@]:1:nhints}"
    fi
}

# Print text below the command line, then redraw the prompt and the line so
# readline's idea of the screen still holds.
_cpcmd_autocomplete_hint() {
    # The redraw needs ${PS1@P} (bash 4.4+); on older shells stay quiet
    # rather than leave the line out of step with readline.
    ((BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4))) || return 0
    local prompt=${PS1@P}
    prompt=${prompt//[$'\001\002']/}
    printf '\n'
    printf '%s\n' "$@"
    printf '%s%s' "$prompt" "${COMP_LINE:0:COMP_POINT}"
    if ((COMP_POINT < ${#COMP_LINE})); then
        # Cursor is mid-line: draw the rest, then put the cursor back.
        printf '\0337%s\0338' "${COMP_LINE:COMP_POINT}"
    fi
}

complete -F _cpcmd_autocomplete cpcmd beacon cpcmd-autocomplete
