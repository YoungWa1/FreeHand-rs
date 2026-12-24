#!/usr/bin/env sh
# FreeHand-rs Linux 一行安装脚本（下载最新 Linux musl 发布包并安装到用户目录，无需 root / Python / Node）：
#
#   curl -fsSL https://raw.githubusercontent.com/YoungWa1/FreeHand-rs/main/scripts/install.sh | sh
#
# 环境变量：FREEHAND_RS_VERSION=<tag> 固定版本；FREEHAND_RS_HOME=<dir> 安装目录（默认 ~/.local/share/freehand-rs）；
# FREEHAND_RS_BIN=<dir> 软链接目录（默认 ~/.local/bin）。安装包内含 freehand-rs（统一运行时，内嵌核心 CLI）/ web/ / LICENSE / README。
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
# 校验文件是安装的一部分（C15）：下载不到或不匹配就拒绝安装，不再静默跳过。
curl -fsSL "$BASE/$ASSET.sha256" -o "$tmp/$ASSET.sha256" || { echo "install.sh: 缺少 $ASSET.sha256，拒绝安装（无法校验完整性）" >&2; exit 1; }
(cd "$tmp" && sha256sum -c "$ASSET.sha256") || { echo "install.sh: SHA256 校验失败" >&2; exit 1; }
# 先解包到临时目录并确认可执行文件存在，再替换旧前缀（C15）：中途失败不会留下半个安装。
mkdir -p "$tmp/stage"
tar -xzf "$tmp/$ASSET" -C "$tmp/stage" --strip-components=1 || { echo "install.sh: 解压失败，保留现有安装" >&2; exit 1; }
[ -x "$tmp/stage/freehand-rs" ] || { echo "install.sh: 安装包里没有 freehand-rs，保留现有安装" >&2; exit 1; }
mkdir -p "$BINDIR"
parent="$(dirname "$PREFIX")"
mkdir -p "$parent"
new="$PREFIX.new.$$"
old="$PREFIX.old.$$"
rm -rf "$new" "$old"
cp -a "$tmp/stage" "$new"
if [ -e "$PREFIX" ]; then mv "$PREFIX" "$old"; fi
if mv "$new" "$PREFIX"; then
  rm -rf "$old"
else
  if [ -e "$old" ]; then mv "$old" "$PREFIX"; fi
  echo "install.sh: 替换安装目录失败，已恢复原安装" >&2
  exit 1
fi
ln -sf "$PREFIX/freehand-rs" "$BINDIR/freehand-rs"
echo "已安装到 $PREFIX（软链接在 $BINDIR）"
echo "加入 PATH 后即可使用： export PATH=\"$BINDIR:\$PATH\""
"$BINDIR/freehand-rs" --version || true
