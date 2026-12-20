#!/usr/bin/env zsh
set -euo pipefail

SCRIPT_DIR="${0:A:h}"
BIN_DIR="${HOME}/bin"
BOX_CFG_DIR="${HOME}/.config/box-remote"
OPENCODE_CFG="${HOME}/.config/opencode/opencode.jsonc"
MCP_BIN="${BIN_DIR}/box-device-mcp"

mkdir -p "${BIN_DIR}" "${BOX_CFG_DIR}"

# Existing OpenCode configurations can keep the old MCP executable name.
unified="${BOX_ADB_INSTALL_BINARY:-${SCRIPT_DIR}/target/release/box-adb}"
if [[ -x "${unified}" ]] && "${unified}" agent-info >/dev/null 2>&1; then
  staged="$(mktemp "${BIN_DIR}/.box-adb.XXXXXXXX")"
  trap 'rm -f "${staged}"' EXIT
  cp -p "${unified}" "${staged}"
  mv -f "${staged}" "${BIN_DIR}/box-adb"
  for bin in box-device-cli box-device-mcp box-mirror; do
    ln -sfn box-adb "${BIN_DIR}/${bin}"
  done
elif [[ -n "${BOX_ADB_INSTALL_BINARY:-}" ]]; then
  echo "Error: BOX_ADB_INSTALL_BINARY must point to a release box-adb with an embedded agent." >&2
  exit 1
else
  for bin in box-device-cli box-device-mcp box-mirror; do
    if [[ -x "${SCRIPT_DIR}/target/release/${bin}" && ! -L "${BIN_DIR}/${bin}" ]]; then
      cp "${SCRIPT_DIR}/target/release/${bin}" "${BIN_DIR}/${bin}"
    fi
  done

  if [[ -f "${SCRIPT_DIR}/target/android-shim/classes.dex" ]]; then
    cp "${SCRIPT_DIR}/target/android-shim/classes.dex" "${BOX_CFG_DIR}/classes.dex"
  fi
  if [[ -f "${SCRIPT_DIR}/target/aarch64-linux-android/release/libbox_device_agent.so" ]]; then
    cp "${SCRIPT_DIR}/target/aarch64-linux-android/release/libbox_device_agent.so" "${BOX_CFG_DIR}/libbox_device_agent.so"
  fi
fi

if [[ ! -x "${MCP_BIN}" ]]; then
  echo "Error: ${MCP_BIN} not found. Run 'cargo build -p box-device-mcp --release' first." >&2
  exit 1
fi

# 2. Register "box-device" MCP server in ~/.config/opencode/opencode.jsonc
mkdir -p "$(dirname "${OPENCODE_CFG}")"
if [[ ! -f "${OPENCODE_CFG}" ]]; then
  cat > "${OPENCODE_CFG}" <<EOF
{
  "mcp": {
    "box-device": {
      "type": "local",
      "command": ["${MCP_BIN}"],
      "enabled": true
    }
  }
}
EOF
  echo "Created ${OPENCODE_CFG} with box-device MCP."
else
  cp "${OPENCODE_CFG}" "${OPENCODE_CFG}.bak-$(date +%Y%m%d-%H%M%S)"
  python3 - "${OPENCODE_CFG}" "${MCP_BIN}" <<'PY'
import re, sys

cfg_path, mcp_bin = sys.argv[1], sys.argv[2]
text = open(cfg_path, "r", encoding="utf-8").read()

entry = (
    '    "box-device": {\n'
    '      "type": "local",\n'
    f'      "command": ["{mcp_bin}"],\n'
    '      "enabled": true\n'
    '    }'
)

if re.search(r'"box-device"\s*:', text):
    print("box-device already configured in", cfg_path)
    sys.exit(0)

m = re.search(r'"mcp"\s*:\s*\{', text)
if m:
    pos = m.end()
    new_text = text[:pos] + "\n" + entry + "," + text[pos:]
else:
    idx = text.rfind("}")
    if idx == -1:
        raise SystemExit("Invalid opencode.jsonc")
    new_text = text[:idx].rstrip() + ',\n  "mcp": {\n' + entry + '\n  }\n}\n'

open(cfg_path, "w", encoding="utf-8").write(new_text)
print("Added box-device MCP to", cfg_path)
PY
fi

# 3. Optional: link skills if --with-skills is passed
if [[ "${1:-}" == "--with-skills" ]]; then
  mkdir -p "${HOME}/.config/opencode/skills"
  for skill in box-adb-remote threads-adb-engagement; do
    src="${HOME}/.gemini/config/skills/${skill}"
    dst="${HOME}/.config/opencode/skills/${skill}"
    if [[ -d "${src}" && ! -e "${dst}" ]]; then
      ln -s "${src}" "${dst}"
      echo "Linked skill: ${dst} -> ${src}"
    fi
  done
fi

echo "Done! Verify MCP handshake:"
echo '{"jsonrpc":"2.0","id":1,"method":"initialize"}' | "${MCP_BIN}"
