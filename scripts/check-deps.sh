#!/usr/bin/env bash
# Verify resolved Git sources separately from the dependency rules for Husk.
#
# Workspace dependency law — fails when a crate depends on an internal crate it
# is not allowed to. Only normal/build edges count; dev-dependencies are free.
#
# The table is a ratchet: it records the edges that exist today. Each refactor
# phase removes edges, never adds them. A crate missing from the table fails,
# so a new crate has to state its allowed dependencies on day one.
set -euo pipefail

cd "$(dirname "$0")/.."

allowed_dependencies() {
  case "$1" in
  # provider implementations (rig, HTTP, config, credentials) over the contract
    agent-llm) echo "agent-llm-core" ;;
  # knowledge and storage — no kernel, no products
    agent-context) echo "" ;;
  # the conversation repository — names no product and no kernel type
    agent-store) echo "agent-llm-core" ;;
  # the coding product's semantics — depends on the kernel, never the reverse
    agent-coding) echo "agent-capabilities agent-context agent-ipc agent-kernel agent-llm-core agent-skills agent-tools-fs" ;;
  # host layer over the kernel — session assembly, commands, modes, sandbox prefs
    agent-browser) echo "" ;;
    agent-computer) echo "" ;;
    agent-tools-computer) echo "agent-tool agent-capabilities agent-computer agent-paths agent-llm-core" ;;
    husk-host) echo "agent-browser agent-computer agent-code-mode agent-capabilities agent-coding agent-skills agent-store agent-context agent-ipc agent-kernel agent-llm agent-llm-core agent-paths agent-plugin agent-sandbox agent-tools-computer agent-tools-fs agent-tools-office agent-tools-serena agent-tools-shell agent-tools-web" ;;
    husk-terminal) echo "" ;;
  # products / frontends — nothing may depend on these
    app-tauri) echo "agent-ipc agent-kernel agent-llm agent-paths agent-sandbox agent-store husk-host agent-plugin agent-skills agent-context agent-llm-core" ;;
    app-desktop) echo "agent-ipc agent-kernel agent-llm agent-paths agent-sandbox agent-store husk-host" ;;
    husk) echo "agent-code-mode agent-context agent-ipc agent-kernel agent-llm agent-paths agent-sandbox agent-skills agent-store husk-host husk-terminal" ;;
    *) return 1 ;;
  esac
}

# Crates nobody may depend on (frontends).
LEAF_PRODUCTS=" husk "

# A path patch leaves the dependency declaration intact. Check the packages
# Cargo actually selected, including the kernel used through the extensions.
meta=$(cargo metadata --locked --format-version 1 | jq -c '
  .workspace_members as $ws
  | [.packages[] | select(.id as $id | $ws | index($id))] as $local
  | [.packages[] | select(.name | startswith("agent-"))
      | select(.id as $id | $ws | index($id) == null)
      | (.source // .manifest_path)] | unique as $sources
  | if ($sources | map(split("?")[0]) | sort) !=
       ["git+https://github.com/1Yie/korei-ext.git", "git+https://github.com/1Yie/korei.git"]
       or any($sources[]; test("\\?rev=([0-9a-f]{40})#\\1$") | not)
    then error("expected one pinned Git revision per korei repository; resolved: \($sources)")
    else {packages: $local} end')
fail=0

edges=$(jq -r '
  ([.packages[].name] | unique) as $ws
  | .packages[]
  | [ .name,
      ([ .dependencies[]
         | select(.kind != "dev")
         | select(.name as $dep
             | ($dep | test("^(agent-|husk-)")) or ($ws | index($dep) != null))
         | .name ] | unique | join(" ")) ]
  | @tsv' <<<"$meta")

while IFS=$'\t' read -r name deps; do
  if ! allowed=$(allowed_dependencies "$name"); then
    echo "FAIL  $name: not in the allowlist in scripts/check-deps.sh — declare its allowed workspace deps"
    fail=1
    continue
  fi
  for dep in $deps; do
    if [[ " ${allowed} " != *" $dep "* ]]; then
      echo "FAIL  $name -> $dep is not allowed (allowed: ${allowed:-none})"
      fail=1
    fi
    if [[ "$LEAF_PRODUCTS" == *" $dep "* ]]; then
      echo "FAIL  $name -> $dep: a frontend/product crate cannot be depended on"
      fail=1
    fi
  done
done <<< "$edges"

if [[ $fail -eq 0 ]]; then
  echo "dependency law: ok"
fi
exit $fail
