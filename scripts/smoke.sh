#!/bin/sh
# Checks that a built program works on this machine: ./scripts/smoke.sh PROGRAM VERSION
set -eu

program="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
home="$(mktemp -d)"
trap 'rm -rf "$home"' EXIT
mkdir "$home/project"
cd "$home/project"
export HOME="$home"

expect() {
    wanted="$1"
    shift
    answer="$("$program" "$@" 2>&1 </dev/null)" || true
    case "$answer" in
        *"$wanted"*) echo "ok: kosmo $*" ;;
        *)
            echo "kosmo $* should say \"$wanted\", but says:" >&2
            echo "$answer" >&2
            exit 1
            ;;
    esac
}

expect "kosmo $2" --version
expect "There are no sessions yet" sessions
expect "anthropic" login
expect "There are no MCP servers" mcp
# Says who it asked, and so proves that encrypted connections work. GitHub may refuse when it is asked too often.
answer="$("$program" update --check 2>&1 </dev/null)" || true
case "$answer" in
    *"KosmoKrator $2"* | *"this is $2"* | *"the server says"*) echo "ok: kosmo update --check" ;;
    *)
        echo "$answer" >&2
        exit 1
        ;;
esac
