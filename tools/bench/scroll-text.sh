#!/usr/bin/env bash
# Terminal scroll for car benches: prints numbered lines at a steady 60 per second.
i=0
while :; do
  i=$((i + 1))
  printf '%06d  The quick brown fox jumps over the lazy dog. 0123456789 ABCDEFGHIJ\n' "$i"
  sleep 0.0167
done
