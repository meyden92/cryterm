#!/bin/sh
# Shows what a script looks like. Does nothing of use.
set -eu

tar -cf - /srv/www | gzip > "backup-$(date +%F).tar.gz"
