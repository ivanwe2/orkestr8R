#!/bin/sh
# Installs ork (https://github.com/ivanwe2/orkestr8R) for you alone, without admin rights:
#
#   curl -fsSL https://raw.githubusercontent.com/ivanwe2/orkestr8R/main/install.sh | sh
#
# It asks GitHub for the latest release, downloads the file for this computer, checks it against GitHub's
# SHA-256, and puts `ork` in ~/.local/bin. It changes nothing else. Later: `ork update`.
#
#   ORK_INSTALL_DIR=/some/folder   put it there instead
#   ORK_VERSION=v0.9.0             that release instead of the latest
#   GITHUB_TOKEN=...               ask GitHub with it (without one it answers 60 times an hour per network)
set -eu

releases=https://api.github.com/repos/ivanwe2/orkestr8R/releases
downloads=https://github.com/ivanwe2/orkestr8R/releases/download

fail() {
  echo "ork wasn't installed: $*" >&2
  exit 1
}

# fetch URL FILE [HEADER]
fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL ${3:+-H "$3"} -o "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget -q ${3:+--header "$3"} -O "$2" "$1"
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

  if [ -n "${ORK_VERSION:-}" ]; then which=tags/v${ORK_VERSION#v}; else which=latest; fi
  fetch "$releases/$which" "$work/release.json" "${GITHUB_TOKEN:+Authorization: Bearer $GITHUB_TOKEN}" ||
    fail "GitHub didn't give the release ($releases/$which).
A 403 or 429 means that your network has asked too often: try again in an hour, or download
$file from https://github.com/ivanwe2/orkestr8R/releases"
  # One key and value a line. A file's digest comes after its name.
  tr ',' '\n' <"$work/release.json" | tr '{' '\n' >"$work/release.txt"
  version=$(awk -F '"' '$2 == "tag_name" { print $4; exit }' "$work/release.txt")
  digest=$(awk -F '"' -v file="$file" \
    '$2 == "name" { name = $4 } $2 == "digest" && name == file { print $4; exit }' "$work/release.txt")
  [ -n "$version" ] || fail "GitHub's answer has no release in it"
  [ -n "$digest" ] || fail "release $version has no $file, or no checksum for it"

  echo "downloading ork ${version#v} ($file)"
  fetch "$downloads/$version/$file" "$work/$file" || fail "downloading $file"
  got=$(sha256 "$work/$file")
  [ "sha256:$got" = "$digest" ] || fail "$file doesn't match its checksum (got $got, GitHub says $digest)"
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
  echo "Next: https://github.com/ivanwe2/orkestr8R#start-here (step 2)"
}

# On the last line, so half a download does nothing.
main
