pub const FISH_INIT_SCRIPT: &str = r#"
# Prevents this from being defined more than once
if not functions -q x
    function x --wraps cd --description "A smarter cd command powered by xneo"
        # Case 1: No arguments. Go home.
        if test -z "$argv"
            cd (command xneo)
            return
        end

        # Case 1.5: Previous directory (cd -)
        if test (count $argv) -eq 1 -a "$argv[1]" = "-"
            cd -
            return
        end

        # Case 2: Check if it's a bookmark
        if test (count $argv) -eq 1
            set -l bookmark_path (command xneo bookmark get "$argv[1]" 2>/dev/null)
            if test -n "$bookmark_path"
                cd "$bookmark_path"
                return
            end
        end

        # Case 3: Argument is a direct, valid path. HIGHEST priority.
        if test -d "$argv[1]"
            cd "$argv[1]"
            return
        end

        # Case 4: Context-Aware Ancestor Matching (now handled by Rust)
        set -l ancestor_path ""
        if test (count $argv) -eq 1
            set ancestor_path (command xneo query --ancestor "$argv[1]" 2>/dev/null)
        end

        # If an ancestor match was found, jump there
        if test -n "$ancestor_path"
            cd "$ancestor_path"
        else
            # Case 5: Global Database Query
            set -l results (command xneo query $argv | string split -n '\n')
            set -l count (count $results)

            if test $count -eq 0
                echo "x: No match found for: $argv" >&2
                # Show similar suggestions
                set -l suggestions (command xneo query --suggest $argv 2>/dev/null | string split -n '\n')
                if test (count $suggestions) -gt 0
                    echo "Did you mean:" >&2
                    for suggestion in $suggestions[1..3]
                        echo "  $suggestion" >&2
                    end
                end
                return 1
            else if test $count -eq 1
                cd "$results[1]"
            else
                # Update: dynamically get fzf configuration
                set -l fzf_opts (command xneo config get fzf_options)
                set -l preview_flag ""
                # `--` is required: fzf_options starts with "-", which string match would
                # otherwise parse as an option.
                if not string match -q -- "*--preview*" "$fzf_opts"
                    set preview_flag "--preview 'sh -c '\''p=\"\$1\"; case \"\$p\" in \"~\"*) p=\"\$HOME\${p#\\~}\";; esac; ls -la \"\$p\" 2>/dev/null | head -n 30'\'' _ {}'"
                end
                set -l choice (printf "%s\n" $results | string replace -r "^$HOME" "~" | eval "fzf $fzf_opts $preview_flag --prompt=\"Select directory: \"")
                if test -n "$choice"
                    cd (string replace -r "^~" $HOME $choice)
                else
                    return 1
                end
            end
        end
    end
end

# Interactive directory selection with fzf
if not functions -q xi
    function xi --description "Interactive directory jumper powered by xneo"
        set -l results (command xneo query --all $argv | string split -n '\n')
        if test (count $results) -eq 0
            echo "xi: No matching directories found" >&2
            return 1
        end
        set -l fzf_opts (command xneo config get fzf_options)
        set -l preview_flag ""
        # `--` is required: fzf_options starts with "-", which string match would
        # otherwise parse as an option.
        if not string match -q -- "*--preview*" "$fzf_opts"
            set preview_flag "--preview 'sh -c '\''p=\"\$1\"; case \"\$p\" in \"~\"*) p=\"\$HOME\${p#\\~}\";; esac; ls -la \"\$p\" 2>/dev/null | head -n 30'\'' _ {}'"
        end
        set -l choice (printf "%s\n" $results | string replace -r "^$HOME" "~" | eval "fzf $fzf_opts $preview_flag --prompt=\"Select directory: \"")
        if test -n "$choice"
            cd (string replace -r "^~" $HOME $choice)
        else
            return 1
        end
    end
end

# Tab completion for x and xi
complete -c x -f -a '(command xneo query --suggest (commandline -ct) 2>/dev/null)'
complete -c xi -f -a '(command xneo query --suggest (commandline -ct) 2>/dev/null)'

# History recording hook
if not functions -q __xneo_add_hook
    function __xneo_add_hook --on-variable PWD
        command xneo add "$PWD" &
    end
end

# Bookmark alias for convenience
if not functions -q xb
    function xb --description "Bookmark management for xneo"
        command xneo bookmark $argv
    end
end
"#;

pub const BASH_INIT_SCRIPT: &str = r#"
# xneo initialization for Bash

x() {
    # Case 1: No arguments, go home
    if [[ $# -eq 0 ]]; then
        cd "$(command xneo)"
        return
    fi

    # Case 1.5: Previous directory (cd -)
    if [[ $# -eq 1 && "$1" == "-" ]]; then
        cd -
        return
    fi

    # Case 2: Check if it's a bookmark
    if [[ $# -eq 1 ]]; then
        local bookmark_path
        bookmark_path=$(command xneo bookmark get "$1" 2>/dev/null)
        if [[ -n "$bookmark_path" ]]; then
            cd "$bookmark_path"
            return
        fi
    fi

    # Case 3: Direct path exists
    if [[ -d "$1" ]]; then
        cd "$1"
        return
    fi

    # Case 4: Context-aware ancestor matching (now handled by Rust)
    if [[ $# -eq 1 ]]; then
        local ancestor_path
        ancestor_path=$(command xneo query --ancestor "$1" 2>/dev/null)
        if [[ -n "$ancestor_path" ]]; then
            cd "$ancestor_path"
            return
        fi
    fi

    # Case 5: Database query
    # No mapfile/readarray here: macOS ships bash 3.2, which predates both (bash 4.0+).
    # `read` in a loop over process substitution is the portable equivalent and gives
    # an empty array for empty output, exactly like mapfile -t.
    local results
    local __xneo_line
    results=()
    while IFS= read -r __xneo_line; do
        results+=("${__xneo_line}")
    done < <(command xneo query "$@")

    case ${#results[@]} in
        0)
            echo "x: No match found for: $*" >&2
            # Show suggestions
            local suggestions
            suggestions=()
            while IFS= read -r __xneo_line; do
                suggestions+=("${__xneo_line}")
            done < <(command xneo query --suggest "$@" 2>/dev/null)
            if [[ ${#suggestions[@]} -gt 0 ]]; then
                echo "Did you mean:" >&2
                # bash array slice: first three suggestions
                printf "  %s\n" "${suggestions[@]:0:3}" >&2
            fi
            return 1
            ;;
        1)
            cd "${results[0]}"
            ;;
        *)
            # Update: dynamically get fzf configuration
            local fzf_opts
            fzf_opts=$(command xneo config get fzf_options)
            local preview_flag=""
            if [[ "$fzf_opts" != *"--preview"* ]]; then
                preview_flag="--preview 'sh -c '\''p=\"\$1\"; case \"\$p\" in \"~\"*) p=\"\$HOME\${p#\\~}\";; esac; ls -la \"\$p\" 2>/dev/null | head -n 30'\'' _ {}'"
            fi
            local choice
            choice=$(printf "%s\n" "${results[@]}" | sed "s|^$HOME|~|" | eval "fzf $fzf_opts $preview_flag --prompt=\"Select directory: \"")
            if [[ -n "$choice" ]]; then
                cd "${choice/#\~/$HOME}"
            else
                return 1
            fi
            ;;
    esac
}

xi() {
    local results
    local __xneo_line
    results=()
    while IFS= read -r __xneo_line; do
        results+=("${__xneo_line}")
    done < <(command xneo query --all "$@")
    if [[ ${#results[@]} -eq 0 ]]; then
        echo "xi: No matching directories found" >&2
        return 1
    fi

    local fzf_opts
    fzf_opts=$(command xneo config get fzf_options)
    local preview_flag=""
    if [[ "$fzf_opts" != *"--preview"* ]]; then
        preview_flag="--preview 'sh -c '\''p=\"\$1\"; case \"\$p\" in \"~\"*) p=\"\$HOME\${p#\\~}\";; esac; ls -la \"\$p\" 2>/dev/null | head -n 30'\'' _ {}'"
    fi
    local choice
    choice=$(printf "%s\n" "${results[@]}" | sed "s|^$HOME|~|" | eval "fzf $fzf_opts $preview_flag --prompt=\"Select directory: \"")
    if [[ -n "$choice" ]]; then
        cd "${choice/#\~/$HOME}"
    else
        return 1
    fi
}

# History recording
__xneo_last_pwd=""
__xneo_add_hook() {
    if [[ "$__xneo_last_pwd" != "$PWD" ]]; then
        __xneo_last_pwd="$PWD"
        command xneo add "$PWD" &
    fi
}

# Set up PROMPT_COMMAND
if [[ "$PROMPT_COMMAND" != *"__xneo_add_hook"* ]]; then
    PROMPT_COMMAND="${PROMPT_COMMAND:+$PROMPT_COMMAND; }__xneo_add_hook"
fi

# Bookmark alias
xb() {
    command xneo bookmark "$@"
}

# Completion for x command
_x_completion() {
    local cur="${COMP_WORDS[COMP_CWORD]}"
    local suggestions
    local __xneo_line
    suggestions=()
    while IFS= read -r __xneo_line; do
        suggestions+=("${__xneo_line}")
    done < <(command xneo query --suggest "$cur" 2>/dev/null)
    COMPREPLY=($(compgen -W "${suggestions[*]}" -- "$cur"))
}

complete -F _x_completion x
complete -F _x_completion xi
"#;

pub const ZSH_INIT_SCRIPT: &str = r#"
# xneo initialization for Zsh

x() {
    # Case 1: No arguments, go home
    if [[ $# -eq 0 ]]; then
        cd "$(command xneo)"
        return
    fi

    # Case 1.5: Previous directory (cd -)
    if [[ $# -eq 1 && "$1" == "-" ]]; then
        cd -
        return
    fi

    # Case 2: Check if it's a bookmark
    if [[ $# -eq 1 ]]; then
        local bookmark_path
        bookmark_path=$(command xneo bookmark get "$1" 2>/dev/null)
        if [[ -n "$bookmark_path" ]]; then
            cd "$bookmark_path"
            return
        fi
    fi

    # Case 3: Direct path exists
    if [[ -d "$1" ]]; then
        cd "$1"
        return
    fi

    # Case 4: Context-aware ancestor matching (now handled by Rust)
    if [[ $# -eq 1 ]]; then
        local ancestor_path
        ancestor_path=$(command xneo query --ancestor "$1" 2>/dev/null)
        if [[ -n "$ancestor_path" ]]; then
            cd "$ancestor_path"
            return
        fi
    fi

    # Case 5: Database query
    # Split on newlines, then drop empty elements: zsh's (f) yields one empty string
    # for empty output, which would make ${#results[@]} 1 and fall through to `cd ""`.
    local -a results
    results=("${(@f)$(command xneo query "$@")}")
    results=("${(@)results:#}")

    case ${#results[@]} in
        0)
            echo "x: No match found for: $*" >&2
            # Show suggestions
            local -a suggestions
            suggestions=("${(@f)$(command xneo query --suggest "$@" 2>/dev/null)}")
            suggestions=("${(@)suggestions:#}")
            if [[ ${#suggestions[@]} -gt 0 ]]; then
                echo "Did you mean:" >&2
                printf "  %s\n" "${suggestions[1,3]}" >&2
            fi
            return 1
            ;;
        1)
            cd "${results[1]}"
            ;;
        *)
            # Update: dynamically get fzf configuration
            local fzf_opts
            fzf_opts=$(command xneo config get fzf_options)
            local preview_cmd='sh -c '\''p="$1"; case "$p" in "~"*) p="$HOME${p#\~}";; esac; ls -la "$p" 2>/dev/null | head -n 30'\'' _ {}'
            local choice
            if [[ "$fzf_opts" == *"--preview"* ]]; then
                choice=$(printf "%s\n" "${results[@]}" | sed "s|^$HOME|~|" | fzf ${(z)fzf_opts} --prompt="Select directory: ")
            else
                choice=$(printf "%s\n" "${results[@]}" | sed "s|^$HOME|~|" | fzf ${(z)fzf_opts} --preview "$preview_cmd" --prompt="Select directory: ")
            fi
            if [[ -n "$choice" ]]; then
                cd "${choice/#\~/$HOME}"
            else
                return 1
            fi
            ;;
    esac
}

xi() {
    # Drop empty elements so empty output gives ${#results[@]} == 0 (see x() above).
    local -a results
    results=("${(@f)$(command xneo query --all "$@")}")
    results=("${(@)results:#}")
    if [[ ${#results[@]} -eq 0 ]]; then
        echo "xi: No matching directories found" >&2
        return 1
    fi

    local fzf_opts
    fzf_opts=$(command xneo config get fzf_options)
    local preview_cmd='sh -c '\''p="$1"; case "$p" in "~"*) p="$HOME${p#\~}";; esac; ls -la "$p" 2>/dev/null | head -n 30'\'' _ {}'
    local choice
    if [[ "$fzf_opts" == *"--preview"* ]]; then
        choice=$(printf "%s\n" "${results[@]}" | sed "s|^$HOME|~|" | fzf ${(z)fzf_opts} --prompt="Select directory: ")
    else
        choice=$(printf "%s\n" "${results[@]}" | sed "s|^$HOME|~|" | fzf ${(z)fzf_opts} --preview "$preview_cmd" --prompt="Select directory: ")
    fi
    if [[ -n "$choice" ]]; then
        cd "${choice/#\~/$HOME}"
    else
        return 1
    fi
}

# History recording hook
__xneo_last_pwd=""
__xneo_add_hook() {
    if [[ "$__xneo_last_pwd" != "$PWD" ]]; then
        __xneo_last_pwd="$PWD"
        command xneo add "$PWD" &>/dev/null &|
    fi
}

# Add to precmd_functions (idempotent: re-sourcing .zshrc must not register twice).
# A string guard is used because `precmd_functions` is *not* defined before the
# first prompt; `(( ! ${precmd_functions[(Ie)...]} ))` errors on an unset array.
if [[ " ${precmd_functions[*]} " != *" __xneo_add_hook "* ]]; then
    precmd_functions+=(__xneo_add_hook)
fi

# Bookmark alias
xb() {
    command xneo bookmark "$@"
}

# Completion for x and xi
_x_completion() {
    local -a suggestions
    suggestions=("${(@f)$(command xneo query --suggest "${words[CURRENT]}" 2>/dev/null)}")
    suggestions=("${(@)suggestions:#}")
    compadd -a suggestions
}
if (( $+functions[compdef] )); then
    compdef _x_completion x xi
fi

"#;

pub const POWERSHELL_INIT_SCRIPT: &str = r#"
# xneo initialization for PowerShell

$script:__xneo_last_pwd = ""

function x {
    param(
        [Parameter(ValueFromRemainingArguments = $true)]
        [string[]]$ArgsList
    )

    # Case 1: No arguments, go home
    if (-not $ArgsList -or $ArgsList.Count -eq 0) {
        $homePath = & xneo
        if ($homePath) {
            Set-Location $homePath
        }
        return
    }

    # Case 1.5: Previous directory (cd -)
    if ($ArgsList.Count -eq 1 -and $ArgsList[0] -eq "-") {
        Set-Location -
        return
    }

    # Case 2: Check if it's a bookmark
    if ($ArgsList.Count -eq 1) {
        $bookmarkPath = & xneo bookmark get $ArgsList[0] 2>$null
        if ($bookmarkPath) {
            Set-Location $bookmarkPath
            return
        }
    }

    # Case 3: Direct path exists
    if (Test-Path -Path $ArgsList[0] -PathType Container) {
        Set-Location $ArgsList[0]
        return
    }

    # Case 4: Context-aware ancestor matching
    if ($ArgsList.Count -eq 1) {
        $ancestorPath = & xneo query --ancestor $ArgsList[0] 2>$null
        if ($ancestorPath) {
            Set-Location $ancestorPath
            return
        }
    }

    # Case 5: Global database query
    $results = @(& xneo query @ArgsList)
    if ($results.Count -eq 0) {
        [Console]::Error.WriteLine("x: No match found for: $($ArgsList -join ' ')")
        $suggestions = @(& xneo query --suggest @ArgsList 2>$null)
        if ($suggestions.Count -gt 0) {
            [Console]::Error.WriteLine("Did you mean:")
            $suggestions | Select-Object -First 3 | ForEach-Object {
                [Console]::Error.WriteLine("  $_")
            }
        }
    } elseif ($results.Count -eq 1) {
        Set-Location $results[0]
    } else {
        $fzfOpts = (& xneo config get fzf_options) -split '\s+' | Where-Object { $_ -ne "" }
        $choice = $results | & fzf @fzfOpts --prompt="Select directory: "
        if ($choice) {
            Set-Location $choice
        }
    }
}

function xi {
    param(
        [Parameter(ValueFromRemainingArguments = $true)]
        [string[]]$ArgsList
    )
    $results = @(& xneo query --all @ArgsList)
    if ($results.Count -eq 0) {
        [Console]::Error.WriteLine("xi: No matching directories found")
        return
    }
    $fzfOpts = (& xneo config get fzf_options) -split '\s+' | Where-Object { $_ -ne "" }
    $choice = $results | & fzf @fzfOpts --prompt="Select directory: "
    if ($choice) {
        Set-Location $choice
    }
}

function xb {
    param(
        [Parameter(ValueFromRemainingArguments = $true)]
        [string[]]$ArgsList
    )
    & xneo bookmark @ArgsList
}

function __xneo_prompt_hook {
    $current = (Get-Location).Path
    if ($script:__xneo_last_pwd -ne $current) {
        $script:__xneo_last_pwd = $current
        Start-Job -ScriptBlock { param($p) & xneo add $p } -ArgumentList $current | Out-Null
    }
}

if (Test-Path Function:\prompt) {
    $script:__xneo_orig_prompt = $Function:\prompt
    function prompt {
        __xneo_prompt_hook
        & $script:__xneo_orig_prompt
    }
} else {
    function prompt {
        __xneo_prompt_hook
        "PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) "
    }
}
"#;
