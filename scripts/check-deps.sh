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
    husk-llm) echo "agent-llm-core" ;;
  # knowledge and storage — no kernel, no products
    husk-context) echo "" ;;
  # the conversation repository — names no product and no kernel type
    husk-store) echo "agent-llm-core" ;;
  # the coding product's semantics — depends on the kernel, never the reverse
    husk-coding) echo "agent-capabilities husk-context agent-ipc agent-kernel agent-llm-core agent-skills agent-tools-fs" ;;
  # host layer over the kernel — session assembly, commands, modes, sandbox prefs
    husk-browser) echo "" ;;
    agent-kernel) echo "agent-ipc agent-llm-core agent-tool" ;;
    agent-computer|agent-sandbox) echo "" ;;
    agent-tools-computer) echo "agent-tool agent-capabilities agent-computer agent-paths agent-llm-core" ;;
    agent-tools-fs) echo "agent-tool agent-capabilities" ;;
    agent-tools-office) echo "agent-tool agent-capabilities agent-sandbox agent-tools-shell" ;;
    husk-host) echo "husk-private-fs husk-device husk-ipc agent-computer agent-code-mode agent-capabilities husk-coding agent-skills husk-store husk-context agent-ipc agent-kernel husk-llm agent-paths agent-plugin agent-sandbox agent-tools-computer agent-tools-fs agent-tools-office agent-tools-serena agent-tools-shell agent-tools-web" ;;
    husk-terminal) echo "" ;;
    husk-core) echo "husk-private-fs agent-skills agent-sandbox agent-kernel husk-llm husk-ipc husk-acp-server husk-context agent-paths husk-store husk-host" ;;
    husk-acp) echo "husk-ipc" ;;
    husk-ipc) echo "husk-private-fs" ;;
    husk-private-fs) echo "" ;;
    husk-acp-server) echo "agent-client-protocol agent-ipc agent-kernel husk-llm agent-paths husk-host" ;;
    husk-device) echo "agent-capabilities agent-computer agent-llm-core agent-paths agent-tool agent-tools-computer husk-browser husk-private-fs" ;;
    husk-desktop) echo "agent-llm-core agent-paths husk-device husk-ipc husk-terminal" ;;
    husk-worker) echo "agent-code-mode" ;;
    *) return 1 ;;
  esac
}

# Crates nobody may depend on (frontends).
LEAF_PRODUCTS=" husk-desktop husk-acp husk-core husk-worker "

# A path patch leaves the dependency declaration intact. Check the packages
# Cargo actually selected, including the kernel used through the extensions.
meta=$(cargo metadata --locked --format-version 1 | jq -c '
  .workspace_root as $root | .workspace_members as $ws
  | [.packages[] | select(.id as $id | $ws | index($id))] as $local
  | [.packages[] | select(.name | startswith("agent-") and (test("^agent-client-protocol(-schema|-derive)?$") | not))
      | select(.id as $id | $ws | index($id) == null)
      | (.source // .manifest_path)] | unique as $sources
  | if ($sources | map(split("?")[0]) | sort) !=
       ["git+https://github.com/1Yie/korei-ext.git", "git+https://github.com/1Yie/korei.git"]
       or any($sources[]; test("\\?rev=([0-9a-f]{40})#\\1$") | not)
    then error("expected one pinned Git revision per korei repository; resolved: \($sources)")
    else {packages: $local, root: $root} end')
fail=0

# Only process entry points own executable targets. The binary names are
# installation contracts (including Zed and the sibling lookup at startup).
jq -e '
  def portable: split("\\") | join("/");
  (.root | portable) as $root
  | {"agent-kernel":"korei/kernel",
     "agent-computer":"korei-ext/computer",
     "agent-sandbox":"korei-ext/sandbox",
     "agent-tools-computer":"korei-ext/tools-computer",
     "agent-tools-fs":"korei-ext/tools-fs",
     "agent-tools-office":"korei-ext/tools-office"} as $vendor
  | [.packages[] | select(.name | startswith("agent-"))] as $overrides
  | if ($overrides | map(.name) | sort) != ($vendor | keys)
       or any($overrides[]; (.manifest_path | portable) != ($root + "/vendor/" + $vendor[.name] + "/Cargo.toml"))
    then error("unexpected Korei workspace override") else . end
  | {"husk-desktop":"husk","husk-core":"husk-core",
     "husk-acp":"husk-acp","husk-worker":"husk-code-mode-worker"} as $apps
  | [.packages[] | select(.name | startswith("husk-"))] as $ours
  | ($ours | map(.name)) as $names
  | if (($apps | keys) - $names | length) > 0 then error("missing application") else . end
  | ($ours | map(select($apps[.name] or .name == "husk-ipc" or .name == "husk-acp-server"))
     | map(.version) | unique) as $versions
  | if ($versions | length) != 1 then error("inconsistent product versions") else . end
  | all($ours[];
      .name as $name
      | $apps[$name] as $binary
      | (if $binary then "apps/" + ($name|ltrimstr("husk-"))
         elif $name == "husk-acp-server" then "crates/acp"
         else "crates/" + ($name|ltrimstr("husk-")) end) as $dir
      | (.manifest_path | portable) == ($root + "/" + $dir + "/Cargo.toml")
        and ([.targets[] | select(.kind | index("bin")) | .name] ==
             (if $binary then [$binary] else [] end))
        and all(.targets[]; .src_path | portable | startswith($root + "/" + $dir + "/")))
' <<<"$meta" >/dev/null || { echo "FAIL  check package layout and binary ownership"; exit 1; }

# Direct edges cannot catch a device adapter pulling a host feature back
# into the desktop. Check each production tree without its test fixtures.
for client in husk-desktop husk-acp husk-worker; do
  tree=$(cargo tree --locked -p "$client" -e normal --prefix none --format '{p}' | awk '{print $1}' | sort -u)
  for bad in husk-host husk-context husk-store husk-llm husk-acp-server agent-kernel ort wasmtime; do
    if grep -Fxq "$bad" <<<"$tree"; then
      echo "FAIL  $client pulls in $bad"
      fail=1
    fi
  done
done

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
