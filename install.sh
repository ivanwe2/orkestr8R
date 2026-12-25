#!/bin/sh
# Installs ork (https://github.com/ivanwe2/orkestr8R) for you alone, without admin rights:
#
#   curl -fsSL https://raw.githubusercontent.com/ivanwe2/orkestr8R/main/install.sh | sh
#
# It asks GitHub for the latest release, downloads the file for this computer, checks it against the release's
# SHA-256, and puts `ork` in ~/.local/bin. It changes nothing else. Later: `ork update`.
#
#   ORK_INSTALL_DIR=/some/folder   put it there instead
#   ORK_VERSION=v0.9.6             that release instead of the latest (v0.9.6 or later)
set -eu

releases=https://github.com/ivanwe2/orkestr8R/releases

fail() {
  echo "ork wasn't installed: $*" >&2
  exit 1
}

# fetch URL FILE
fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL -o "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -O "$2" "$1"
  else
    fail "it needs curl or wget"
  fi
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1"
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1"
  else
    openssl dgst -sha256 -r "$1"
  fi | cut -d ' ' -f 1
}

# The names of the release's files, as in .github/workflows/release.yml.
file_for_this_computer() {
  arch=$(uname -m)
  case $(uname -s) in
    Linux) os=linux ;;
    Darwin)
      os=macos
      # A terminal under Rosetta says x86_64 on Apple's own chip.
      if [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then arch=arm64; fi
      ;;
    MINGW* | MSYS* | CYGWIN*)
      fail "on Windows, run this in PowerShell: irm https://raw.githubusercontent.com/ivanwe2/orkestr8R/main/install.ps1 | iex"
      ;;
    *) fail "there's no file for $(uname -s)" ;;
  esac
  case $arch in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) fail "there's no file for a $arch processor" ;;
  esac
  echo "ork-$arch-$os.tar.gz"
}

# How to put $dir on the PATH of the shell in use, as one line to copy.
path_line() {
  case ${SHELL:-} in
    */fish) echo "fish_add_path \"$dir\"" ;;
    */zsh) echo "echo 'export PATH=\"$dir:\$PATH\"' >> ~/.zshrc" ;;
    */bash) echo "echo 'export PATH=\"$dir:\$PATH\"' >> ~/.bashrc" ;;
    *) echo "echo 'export PATH=\"$dir:\$PATH\"' >> ~/.profile" ;;
  esac
}

main() {
  file=$(file_for_this_computer)
  dir=${ORK_INSTALL_DIR:-$HOME/.local/bin}
  mkdir -p "$dir" || fail "can't make the folder $dir"
  work=$(mktemp -d "$dir/.ork-install.XXXXXX") || fail "can't write to $dir"
  trap 'rm -rf "$work"' EXIT
  trap 'exit 1' HUP INT TERM

  # The releases, newest first, without test versions (v1.0.0-rc.1). From the project's feed: GitHub's API answers only
  # 60 times an hour per network.
  if [ -n "${ORK_VERSION:-}" ]; then
    versions=v${ORK_VERSION#v}
  else
    fetch "$releases.atom" "$work/releases.atom" || fail "GitHub didn't give its list of releases ($releases)"
    versions=$(sed -n 's|.*href="[^"]*/releases/tag/\(v[0-9.]*\)".*|\1|p' "$work/releases.atom" | head -n 5)
    [ -n "$versions" ] || fail "GitHub's list has no release in it ($releases)"
  fi
  # The first that has a file for this computer: a new release may still wait for one.
  version=
  for candidate in $versions; do
    if fetch "$releases/download/$candidate/$file.sha256" "$work/sum" 2>/dev/null; then
      version=$candidate
      break
    fi
    echo "ork ${candidate#v} has no $file (yet)"
  done
  [ -n "$version" ] || fail "no $file with its checksum beside it (releases have one since v0.9.6). See $releases"
  digest=$(cut -d ' ' -f 1 <"$work/sum")

  echo "downloading ork ${version#v} ($file)"
  fetch "$releases/download/$version/$file" "$work/$file" || fail "downloading $file"
  got=$(sha256 "$work/$file")
  [ "$got" = "$digest" ] || fail "$file doesn't match its checksum (got $got, the release says $digest)"
  tar -xzf "$work/$file" -C "$work" ork || fail "unpacking $file"
  said=$("$work/ork" --version) || fail "the new ork doesn't start on this computer"
  [ "$said" = "ork ${version#v}" ] || fail "the new file says it's \"$said\", not ${version#v}"
  mv -f "$work/ork" "$dir/ork" || fail "can't write $dir/ork"
  echo "$said is in $dir"

  case ":$PATH:" in
    *":$dir:"*)
      first=$(command -v ork || true)
      if [ "$first" != "$dir/ork" ]; then
        echo "but \`ork\` still starts $first, which comes first on your PATH. Remove that one if this should replace it."
      fi
      ;;
    *)
      echo "It isn't on your PATH yet. Run this, then open a new terminal:"
      echo "  $(path_line)"
      ;;
  esac
  echo "Next, in the repo you want to work on: ork init"
}

# On the last line, so half a download does nothing.
main
