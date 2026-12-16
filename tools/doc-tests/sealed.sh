#!/bin/bash
# Run a command that can see only this folder (as /work) and system programs. Home and /tmp are empty and thrown away.
here="$(cd "$(dirname "$0")" && pwd)"
exec bwrap --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/sbin /sbin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
  --ro-bind /etc /etc --ro-bind-try /run/systemd/resolve /run/systemd/resolve --proc /proc --dev /dev --tmpfs /tmp \
  --tmpfs "$HOME" \
  --bind "$here" /work --chdir /work --unshare-pid --unshare-ipc --die-with-parent \
  --clearenv --setenv HOME "$HOME" --setenv USER "$USER" --setenv PATH /usr/bin --setenv LANG C.UTF-8 --setenv TERM dumb "$@"
