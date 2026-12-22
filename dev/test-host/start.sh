#!/bin/sh
# Starts the SSH server with a host key of its own, which is not in the image.
set -eu

[ -f /etc/ssh/ssh_host_ed25519_key ] ||
    ssh-keygen -q -t ed25519 -N '' -C test-host -f /etc/ssh/ssh_host_ed25519_key

# sshd wants the file to belong to the user, the mounted one belongs to
# whoever runs Docker.
install -d -m 700 -o dev -g dev /home/dev/.ssh
install -m 600 -o dev -g dev /run/test-host.pub /home/dev/.ssh/authorized_keys

mkdir -p /run/sshd
exec /usr/sbin/sshd -D -e
