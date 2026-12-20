#!/usr/bin/env bash
set -euo pipefail

# Manages the local always-on systemd --user service for aice-monitor.
# Strictly binds to 127.0.0.1 and NEVER deletes ~/.aice/telemetry/*.

SERVICE_NAME="aice-monitor.service"
HOST="127.0.0.1"
PORT="${AICE_MONITOR_PORT:-3131}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
TEMPLATE_FILE="${SCRIPT_DIR}/systemd/aice-monitor.service.template"
MANIFEST_PATH="${SCRIPT_DIR}/Cargo.toml"

BIN_DIR="${HOME}/.local/bin"
BIN_PATH="${BIN_DIR}/aice-monitor"
UNIT_DIR="${HOME}/.config/systemd/user"
UNIT_PATH="${UNIT_DIR}/${SERVICE_NAME}"

die() {
  printf 'error: %s\n' "$1" >&2
  exit 1
}

validate_port() {
  if [[ ! "${PORT}" =~ ^[0-9]+$ ]]; then
    die "AICE_MONITOR_PORT must be numeric (got '${PORT}')"
  fi
  if (( PORT < 1024 || PORT > 65535 )); then
    die "AICE_MONITOR_PORT must be between 1024 and 65535 (got '${PORT}')"
  fi
}

render_unit() {
  if [[ ! -f "${TEMPLATE_FILE}" ]]; then
    die "missing systemd template: ${TEMPLATE_FILE}"
  fi
  local content
  content="$(<"${TEMPLATE_FILE}")"
  content="${content//__PORT__/${PORT}}"
  content="${content//__BIN_PATH__/${BIN_PATH}}"
  printf '%s\n' "${content}"
}

check_linger() {
  local user_name="${USER:-$(id -un)}"
  local linger_out=""
  if ! command -v loginctl >/dev/null 2>&1; then
    printf 'linger: unavailable (loginctl not found)\n'
    return 0
  fi
  linger_out="$(loginctl show-user "${user_name}" -p Linger 2>/dev/null || true)"
  if [[ "${linger_out}" == "Linger=yes" ]]; then
    printf 'linger: Linger=yes (starts on cold boot before login)\n'
  elif [[ "${linger_out}" == "Linger=no" ]]; then
    printf 'linger: Linger=no (service starts on user login only)\n'
    printf 'note: to enable pre-login cold-boot startup, run:\n'
    printf '  sudo loginctl enable-linger "%s"\n' "${user_name}"
  else
    printf 'linger: unknown (%s)\n' "${linger_out:-no output}"
  fi
}

wait_for_health() {
  local url="http://${HOST}:${PORT}/api/health"
  local attempt
  local max_attempts=20
  if ! command -v curl >/dev/null 2>&1; then
    printf 'health: skipped (curl not found)\n'
    return 0
  fi
  for (( attempt = 1; attempt <= max_attempts; attempt++ )); do
    local code
    code="$(curl -sS -o /dev/null -w '%{http_code}' --max-time 2 "${url}" 2>/dev/null || true)"
    if [[ "${code}" == "200" ]]; then
      printf 'health: 200 OK (%s)\n' "${url}"
      return 0
    fi
    sleep 0.25
  done
  die "health check did not return 200 OK at ${url} after ${max_attempts} attempts"
}

cmd_install() {
  validate_port
  command -v cargo >/dev/null 2>&1 || die "cargo not found in PATH"
  command -v systemctl >/dev/null 2>&1 || die "systemctl not found in PATH"
  [[ -f "${MANIFEST_PATH}" ]] || die "missing Cargo.toml: ${MANIFEST_PATH}"

  printf 'building aice-monitor (release)...\n'
  cargo build --release --manifest-path "${MANIFEST_PATH}"

  local built_bin=""
  local candidate
  for candidate in \
    "${CARGO_TARGET_DIR:+${CARGO_TARGET_DIR}/release/aice-monitor}" \
    "${SCRIPT_DIR}/target/release/aice-monitor" \
    "${REPO_ROOT}/target/release/aice-monitor"; do
    if [[ -n "${candidate}" && -x "${candidate}" ]]; then
      built_bin="${candidate}"
      break
    fi
  done
  [[ -n "${built_bin}" && -x "${built_bin}" ]] || die "built binary not found at CARGO_TARGET_DIR or target/release/aice-monitor"

  mkdir -p "${BIN_DIR}" "${UNIT_DIR}"

  local tmp_bin tmp_unit
  tmp_bin="$(mktemp "${BIN_DIR}/.aice-monitor.XXXXXX")"
  tmp_unit="$(mktemp "${UNIT_DIR}/.aice-monitor.service.XXXXXX")"
  trap 'rm -f "${tmp_bin:-}" "${tmp_unit:-}"' EXIT

  cp "${built_bin}" "${tmp_bin}"
  chmod 0755 "${tmp_bin}"
  mv -f "${tmp_bin}" "${BIN_PATH}"
  tmp_bin=""

  render_unit > "${tmp_unit}"
  chmod 0644 "${tmp_unit}"
  mv -f "${tmp_unit}" "${UNIT_PATH}"
  tmp_unit=""

  trap - EXIT

  systemctl --user daemon-reload
  systemctl --user enable --now "${SERVICE_NAME}"
  systemctl --user restart "${SERVICE_NAME}"

  wait_for_health
  check_linger
  printf 'installed: %s -> %s (http://%s:%s)\n' "${UNIT_PATH}" "${BIN_PATH}" "${HOST}" "${PORT}"
}

cmd_status() {
  validate_port
  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user status "${SERVICE_NAME}" --no-pager || true
  else
    printf 'systemctl: not found\n'
  fi

  printf '\n--- health ---\n'
  if command -v curl >/dev/null 2>&1; then
    curl -fsS --max-time 2 "http://${HOST}:${PORT}/api/health" && printf '\n' || printf 'health: unreachable\n'
  else
    printf 'health: skipped (curl not found)\n'
  fi

  printf '\n--- socket ---\n'
  if command -v ss >/dev/null 2>&1; then
    ss -tlnp 2>/dev/null | grep -E ":${PORT}([[:space:]]|$)" || printf 'no listener on port %s\n' "${PORT}"
  else
    printf 'socket: skipped (ss not found)\n'
  fi

  printf '\n--- linger ---\n'
  check_linger
}

cmd_uninstall() {
  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user disable --now "${SERVICE_NAME}" 2>/dev/null || true
  fi
  if [[ -f "${UNIT_PATH}" ]]; then
    rm -f "${UNIT_PATH}"
    printf 'removed unit: %s\n' "${UNIT_PATH}"
  fi
  if [[ -f "${BIN_PATH}" ]]; then
    rm -f "${BIN_PATH}"
    printf 'removed binary: %s\n' "${BIN_PATH}"
  fi
  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload || true
  fi
  printf 'preserved telemetry: %s/.aice/telemetry (not touched)\n' "${HOME}"
}

usage() {
  printf 'usage: %s {install|status|uninstall|check-linger|render}\n' "$0"
  printf 'env:   AICE_MONITOR_PORT (default: 3131, host fixed to 127.0.0.1)\n'
}

main() {
  local action="${1:-}"
  case "${action}" in
    install) cmd_install ;;
    status) cmd_status ;;
    uninstall) cmd_uninstall ;;
    check-linger) check_linger ;;
    render)
      validate_port
      render_unit
      ;;
    *)
      usage >&2
      exit 2
      ;;
  esac
}

main "$@"
