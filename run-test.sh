#!/bin/sh
cd "$(dirname "$0")" || exit 1
exec cargo run --locked --quiet --example replay_suite -- "$@"
