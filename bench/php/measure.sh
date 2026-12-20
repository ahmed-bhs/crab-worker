#!/bin/sh
# Runs a command, then prints "<seconds> <peak MB>": wall time, and the highest memory of the
# container (cgroup v2, without the inactive file cache, as docker stats shows it). Adding up the
# RSS of each PHP process would count the memory they share once per process.
cgroup=/sys/fs/cgroup
used() { echo $(( $(cat $cgroup/memory.current) - $(awk '$1 == "inactive_file" { print $2 }' $cgroup/memory.stat) )); }
peak=/tmp/peak; echo 0 > $peak
( while :; do
    total=$(used)
    [ "$total" -gt "$(cat $peak)" ] && echo "$total" > $peak
    sleep 0.1
  done ) &
sampler=$!
start=$(date +%s.%N)
"$@" > /dev/null 2>&1
end=$(date +%s.%N)
kill $sampler
echo "$(echo "$end - $start" | bc) $(( $(cat $peak) / 1048576 ))"
