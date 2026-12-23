#!/usr/bin/env bash
# xhsctl 安装脚本：从 GitHub Releases 下载对应平台的预编译二进制。
# 用法：curl -fsSL https://raw.githubusercontent.com/kabishou11/xhsctl/main/scripts/install.sh | bash
set -euo pipefail

REPO="kabishou11/xhsctl"
INSTALL_DIR="${XHSCTL_INSTALL_DIR:-$HOME/.local/bin}"
VERSION="${XHSCTL_VERSION:-latest}"
# 可覆盖下载基址（GitHub 访问慢时指向镜像/自建镜像，布局同 releases）
BASE_URL="${XHSCTL_DOWNLOAD_BASE:-https://github.com/$REPO/releases}"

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
  url="$BASE_URL/latest/download/xhsctl-$target.tar.gz"
else
  url="$BASE_URL/download/$VERSION/xhsctl-$target.tar.gz"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
archive="xhsctl-$target.tar.gz"
echo "下载 $url ..."
curl -fsSL "$url" -o "$tmp/$archive"
if curl -fsSL "$url.sha256" -o "$tmp/$archive.sha256" 2>/dev/null; then
  echo "校验 SHA-256 ..."
  if command -v shasum >/dev/null 2>&1; then
    (cd "$tmp" && shasum -a 256 -c "$archive.sha256")
  elif command -v sha256sum >/dev/null 2>&1; then
    (cd "$tmp" && sha256sum -c "$archive.sha256")
  else
    echo "警告：未找到 shasum/sha256sum，跳过校验" >&2
  fi
fi
tar -xzf "$tmp/$archive" -C "$tmp"
binary="$tmp/xhsctl-$target/xhsctl"
if [ ! -f "$binary" ]; then
  # 兼容旧压缩包（根目录直接是 xhsctl）
  binary="$tmp/xhsctl"
fi
if [ ! -f "$binary" ]; then
  echo "错误：压缩包内未找到 xhsctl 可执行文件" >&2
  exit 1
fi
mkdir -p "$INSTALL_DIR"
install -m 755 "$binary" "$INSTALL_DIR/xhsctl"
echo "已安装到 $INSTALL_DIR/xhsctl（${target}）"
echo "提示：确保 $INSTALL_DIR 在 PATH 中；首次使用请运行 xhsctl login。"
