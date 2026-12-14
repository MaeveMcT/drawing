#!/bin/sh

actual=$(mktemp "${TMPDIR:-/tmp}/draw-app-state.XXXXXX") || exit 1
log=$(mktemp "${TMPDIR:-/tmp}/draw-app-replay.XXXXXX") || exit 1
summary=$(mktemp "${TMPDIR:-/tmp}/draw-app-summary.XXXXXX") || exit 1
compiled="$actual.rae"
trap 'rm -f "$actual" "$log" "$summary" "$compiled"'  EXIT HUP INT TERM

failure_count=0
record_failure() {
    failure_count=$((failure_count + 1))
    printf '  - %s\n' "$1" >>"$summary"
}

if ! cargo test --locked; then
    echo "FAIL - Rust tests failed"
    record_failure "Rust tests"
fi

for expected in tests/*/expected-state.json; do
    test_dir=$(dirname "$expected")
    test_name=$(basename "$test_dir")
    replay="$test_dir/$test_name.rae"

    if [ -f "$test_dir/$test_name.steps" ]; then
        replay=$compiled
        if ! python3 tests/replay.py "$test_dir/$test_name.steps" >"$compiled"; then
            record_failure "$test_name: invalid scenario"
            continue
        fi
    fi
    if [ ! -f "$replay" ]; then
        echo "FAIL - missing replay file: $replay"
        record_failure "$test_name: missing replay file"
        continue
    fi

    # Do not let output from a previous replay hide a failure to produce this replay's files.
    : >"$actual"
    : >"$log"

    set -- test \
        --replay-path "$replay" \
        --snapshot-path "$actual" \
        --quit-after-replay \
        --background
    if [ -f "$test_dir/clipboard.png" ]; then
        set -- "$@" --clipboard-image-path "$test_dir/clipboard.png"
    elif [ -f "$test_dir/clipboard.txt" ]; then
        set -- "$@" --clipboard-text-path "$test_dir/clipboard.txt"
    fi

    if ! cargo run --locked --quiet -- "$@" >"$log" 2>&1; then
        cat "$log"
        echo "FAIL - replay failed: $test_name"
        record_failure "$test_name: replay failed"
        continue
    fi

    if [ ! -s "$actual" ]; then
        echo "FAIL - no snapshot produced: $test_name (replay may have closed early)"
        tail -n 20 "$log"
        record_failure "$test_name: missing snapshot"
        continue
    fi

    # diff writes the complete unified diff as the test runs.
    if diff -u "$expected" "$actual"; then
        echo "PASS - $test_name"
    else
        echo "FAIL - replay state differs: $test_name"
        record_failure "$test_name: replay state differs"
    fi
done

if python3 -B tests/check_debug.py; then
    echo "PASS - normal and debugger traces agree"
else
    record_failure "debug tools: trace comparison"
fi

if [ "$failure_count" -ne 0 ]; then
    echo
    echo "$failure_count test failure(s):"
    cat "$summary"
    exit 1
fi

echo
echo "All tests passed"
