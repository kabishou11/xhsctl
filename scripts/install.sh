#!/usr/bin/env bash
# xhsctl 安装脚本：从 GitHub Releases 下载对应平台的预编译二进制。
# 用法：curl -fsSL https://raw.githubusercontent.com/kabishou11/xhsctl/main/scripts/install.sh | bash
set -euo pipefail

REPO="kabishou11/xhsctl"
INSTALL_DIR="${XHSCTL_INSTALL_DIR:-$HOME/.local/bin}"
VERSION="${XHSCTL_VERSION:-latest}"

os="$(uname -s | tr '[:upper:]' '[:lower:]')"
arch="$(uname -m)"
case "$os-$arch" in
  darwin-arm64) target="aarch64-apple-darwin" ;;
  darwin-x86_64) target="x86_64-apple-darwin" ;;
  linux-x86_64) target="x86_64-unknown-linux-musl" ;;
  linux-aarch64|linux-arm64) target="aarch64-unknown-linux-musl" ;;
  *) echo "不支持的平台: $os-$arch" >&2; exit 1 ;;
esac

if [ "$VERSION" = "latest" ]; then
  url="https://github.com/$REPO/releases/latest/download/xhsctl-$target.tar.gz"
else
  url="https://github.com/$REPO/releases/download/$VERSION/xhsctl-$target.tar.gz"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
echo "下载 $url ..."
curl -fsSL "$url" -o "$tmp/xhsctl.tar.gz"
tar -xzf "$tmp/xhsctl.tar.gz" -C "$tmp"
mkdir -p "$INSTALL_DIR"
install -m 755 "$tmp/xhsctl" "$INSTALL_DIR/xhsctl"
echo "已安装到 $INSTALL_DIR/xhsctl"
echo "提示：确保 $INSTALL_DIR 在 PATH 中；首次使用请运行 xhsctl login。"
