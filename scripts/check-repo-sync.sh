#!/usr/bin/env bash
# Compare a local/Helium ref with the public GitHub box-adb repository.
#
# Usage: scripts/check-repo-sync.sh [--no-fetch] [--code-only] [REF]
#   REF           ref to compare against public main (default: helium/main, else main)
#   --no-fetch    compare against the existing public/main ref instead of fetching
#   --code-only   only check source/tooling paths (exit 1 if they differ)
#
# Exit status: 0 = trees match, 1 = differences, 2 = usage/setup error.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

fetch=1
code_only=0
ref=""
while (($#)); do
    case "$1" in
        --no-fetch) fetch=0 ;;
        --code-only) code_only=1 ;;
        -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
        -*) echo "unknown option: $1" >&2; exit 2 ;;
        *) ref=$1 ;;
    esac
    shift
done

if [[ -z $ref ]]; then
    if git rev-parse --verify --quiet refs/remotes/helium/main >/dev/null; then
        ref=helium/main
    else
        ref=main
    fi
fi
git rev-parse --verify --quiet "$ref^{commit}" >/dev/null || {
    echo "unknown ref: $ref" >&2
    exit 2
}

public_url="${BOX_ADB_PUBLIC_REMOTE:-https://github.com/bizbox-asia/box-adb.git}"
if ((fetch)); then
    if git fetch --quiet "$public_url" main 2>/dev/null; then
        public="$(git rev-parse FETCH_HEAD)"
    else
        echo "warning: fetch from $public_url failed, using public/main" >&2
        public="$(git rev-parse --verify --quiet public/main)" || {
            echo "no local public/main ref; run once with network access" >&2
            exit 2
        }
    fi
else
    public="$(git rev-parse --verify --quiet public/main)" || {
        echo "no local public/main ref; run without --no-fetch first" >&2
        exit 2
    }
fi

code_paths=(crates Cargo.toml Cargo.lock scripts android-shim install.sh install.ps1 .cargo)

print_ref() {
    printf '%s (%s)\n' "$(git log -1 --format='%h %s' "$1")" "$1"
}
echo "public GitHub: $(print_ref "$public")"
echo "local        : $(print_ref "$ref")"

code_count=$(git diff --name-only "$public" "$ref" -- "${code_paths[@]}" | wc -l | tr -d ' ')
total_count=$(git diff --name-only "$public" "$ref" | wc -l | tr -d ' ')

report() {
    local label=$1
    shift
    local stat
    stat=$(git diff --stat "$public" "$ref" -- "$@")
    if [[ -n $stat ]]; then
        printf '\n== %s\n%s\n' "$label" "$stat"
    fi
}

report "Code & tooling ($code_count files)" "${code_paths[@]}"
if ((!code_only)); then
    report "Docs & other" . ':(exclude)crates' ':(exclude)Cargo.toml' ':(exclude)Cargo.lock' \
        ':(exclude)scripts' ':(exclude)android-shim' ':(exclude)install.sh' \
        ':(exclude)install.ps1' ':(exclude).cargo'

    only_public=$(git diff --name-status "$public" "$ref" | awk -F'\t' '$1=="D" {print "  " $2}')
    only_local=$(git diff --name-status "$public" "$ref" | awk -F'\t' '$1=="A" {print "  " $2}')
    if [[ -n $only_public ]]; then
        printf '\n== Only in public GitHub (missing locally)\n%s\n' "$only_public"
    fi
    if [[ -n $only_local ]]; then
        printf '\n== Only locally (not in public GitHub)\n%s\n' "$only_local"
    fi
fi

if ((code_only)); then
    if ((code_count == 0)); then
        echo; echo "code & tooling: in sync"
        exit 0
    fi
    echo; echo "code & tooling: $code_count file(s) differ"
    exit 1
fi

if ((total_count == 0)); then
    echo; echo "trees: in sync"
    exit 0
fi
echo; echo "trees: $total_count file(s) differ ($code_count in code & tooling)"
exit 1
