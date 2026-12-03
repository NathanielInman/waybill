#!/usr/bin/env bash
# Ubuntu 24.04 packages Taskwarrior 2, which Waybill does not read. Homebrew,
# which GitHub's Ubuntu images carry, has Taskwarrior 3.
set -euo pipefail
brew=/home/linuxbrew/.linuxbrew/bin/brew
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1
"$brew" install task
sudo ln -sf "$("$brew" --prefix)/bin/task" /usr/local/bin/task
version="$(task --version)"
echo "Taskwarrior $version"
[[ $version == 3.* ]] || { echo "error: this is not Taskwarrior 3" >&2; exit 1; }
