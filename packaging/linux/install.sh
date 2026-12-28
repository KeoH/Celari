#!/usr/bin/env bash
set -euo pipefail

# Installs Celaryr binaries (celaryr-app, celaryr-cli), desktop launcher, and icon.
# Default: user-local install under ~/.local (no root required).
# Pass --system to install system-wide under /usr/local (requires root/sudo).

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

PREFIX="${HOME}/.local"
if [[ "${1:-}" == "--system" ]]; then
  PREFIX="/usr/local"
fi

BIN_DIR="${PREFIX}/bin"
APPS_DIR="${PREFIX}/share/applications"
ICONS_DIR="${PREFIX}/share/icons/hicolor/scalable/apps"

mkdir -p "${BIN_DIR}" "${APPS_DIR}" "${ICONS_DIR}"

install -m 755 "${SCRIPT_DIR}/celaryr-app" "${BIN_DIR}/celaryr-app"
install -m 755 "${SCRIPT_DIR}/celaryr-cli" "${BIN_DIR}/celaryr-cli"
install -m 644 "${SCRIPT_DIR}/celaryr.svg" "${ICONS_DIR}/celaryr.svg"

sed \
  -e "s|^Exec=.*|Exec=${BIN_DIR}/celaryr-app|" \
  -e "s|^Icon=.*|Icon=celaryr|" \
  "${SCRIPT_DIR}/celaryr.desktop" > "${APPS_DIR}/celaryr.desktop"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "${APPS_DIR}" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "${PREFIX}/share/icons/hicolor" || true

echo "Celaryr installed to ${PREFIX}"
echo "  - Desktop app: ${BIN_DIR}/celaryr-app"
echo "  - Headless CLI: ${BIN_DIR}/celaryr-cli"
echo "  - Launcher: ${APPS_DIR}/celaryr.desktop"
