#!/bin/sh
# Runs a command, then prints "<seconds> <peak MB>": wall time, and the highest total resident
# memory of every PHP process at once (the worker and, with --concurrency, its children).
peak=/tmp/peak; echo 0 > $peak
( while :; do
    total=$(ps -C php -o rss= | awk '{ s += $1 } END { print s + 0 }')
    [ "$total" -gt "$(cat $peak)" ] && echo "$total" > $peak
    sleep 0.1
  done ) &
sampler=$!
start=$(date +%s.%N)
"$@" > /dev/null 2>&1
end=$(date +%s.%N)
kill $sampler
echo "$(echo "$end - $start" | bc) $(( $(cat $peak) / 1024 ))"
