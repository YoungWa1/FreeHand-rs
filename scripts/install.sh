#!/usr/bin/env sh
# FreeHand-rs Linux 一行安装脚本（下载最新 Linux musl 发布包并安装到用户目录，无需 root / Python / Node）：
#
#   curl -fsSL https://raw.githubusercontent.com/YoungWa1/FreeHand-rs/main/scripts/install.sh | sh
#
# 环境变量：FREEHAND_RS_VERSION=<tag> 固定版本；FREEHAND_RS_HOME=<dir> 安装目录（默认 ~/.local/share/freehand-rs）；
# FREEHAND_RS_BIN=<dir> 软链接目录（默认 ~/.local/bin）。安装包内含 freehand / freehand-rs / web/ / LICENSE / README。
set -eu
REPO="${FREEHAND_RS_REPO:-YoungWa1/FreeHand-rs}"
VERSION="${FREEHAND_RS_VERSION:-latest}"
ASSET="freehand-rs-linux-x86_64.tar.gz"
if [ "$VERSION" = "latest" ]; then
  BASE="https://github.com/$REPO/releases/latest/download"
else
  BASE="https://github.com/$REPO/releases/download/$VERSION"
fi
PREFIX="${FREEHAND_RS_HOME:-$HOME/.local/share/freehand-rs}"
BINDIR="${FREEHAND_RS_BIN:-$HOME/.local/bin}"
command -v curl >/dev/null 2>&1 || { echo "install.sh: 需要 curl" >&2; exit 1; }
command -v tar >/dev/null 2>&1 || { echo "install.sh: 需要 tar" >&2; exit 1; }
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT INT TERM
echo "下载 $BASE/$ASSET ..."
curl -fsSL "$BASE/$ASSET" -o "$tmp/$ASSET"
if curl -fsSL "$BASE/$ASSET.sha256" -o "$tmp/$ASSET.sha256" 2>/dev/null; then
  (cd "$tmp" && sha256sum -c "$ASSET.sha256") || { echo "install.sh: SHA256 校验失败" >&2; exit 1; }
else
  echo "install.sh: 未找到 SHA256 文件，跳过校验" >&2
fi
rm -rf "$PREFIX"
mkdir -p "$PREFIX" "$BINDIR"
tar -xzf "$tmp/$ASSET" -C "$PREFIX" --strip-components=1
ln -sf "$PREFIX/freehand" "$BINDIR/freehand"
ln -sf "$PREFIX/freehand-rs" "$BINDIR/freehand-rs"
echo "已安装到 $PREFIX（软链接在 $BINDIR）"
echo "加入 PATH 后即可使用： export PATH=\"$BINDIR:\$PATH\""
"$BINDIR/freehand-rs" --version || true
