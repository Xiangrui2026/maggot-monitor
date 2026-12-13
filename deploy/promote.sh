#!/bin/bash
set -euo pipefail
cd /opt/maggot-monitor
umask 077
exec 9>deploy.lock
flock -n 9 || exit 0
export GIT_SSH_COMMAND='ssh -o BatchMode=yes -o ConnectTimeout=10 -i /opt/maggot-monitor/github -o UserKnownHostsFile=/opt/maggot-monitor/known_hosts -o StrictHostKeyChecking=yes'
test -d releases.git || git init --bare -q releases.git
repo=(git --git-dir=releases.git)
"${repo[@]}" fetch --quiet --depth=1 git@github.com:Xiangrui2026/maggot-monitor.git refs/heads/production
commit=$("${repo[@]}" rev-parse FETCH_HEAD)
export REVISION
REVISION=$("${repo[@]}" show "$commit:revision")
[[ $REVISION =~ ^[0-9a-f]{40}$ ]]
previous=$(cat current 2>/dev/null || true)
compose=(docker compose -p maggot-monitor)
if [[ $previous == "$REVISION" ]]; then
  if [[ -z $("${compose[@]}" ps -q monitor) ]]; then
    "${compose[@]}" up --wait -d --pull never
  fi
  exit 0
fi
install -d -m 0755 empty
install -d -m 0700 -o 65532 -g 65532 data
work=$(mktemp -d)
trap 'rm -f "$work/monitor" "$work/checks.json"; rmdir "$work"' EXIT
for file in monitor checks.json; do
  "${repo[@]}" show "$commit:$file" > "$work/$file"
done
chmod 555 "$work/monitor"
chmod 444 "$work/checks.json"
tar -C "$work" -cf - monitor checks.json | docker import - "maggot-monitor:$REVISION"
if ! "${compose[@]}" up --wait --wait-timeout 45 -d --pull never ||
   ! "${compose[@]}" exec -T monitor /monitor --check; then
  if [[ $previous =~ ^[0-9a-f]{40}$ ]]; then
    REVISION="$previous" "${compose[@]}" up --wait --wait-timeout 45 -d --pull never
  fi
  exit 1
fi
old=$(cat previous 2>/dev/null || true)
echo "$previous" > previous
echo "$REVISION" > current.new
mv current.new current
if [[ $old =~ ^[0-9a-f]{40}$ && $old != "$previous" && $old != "$REVISION" ]]; then
  docker image rm "maggot-monitor:$old" || true
fi
echo "Deployed $REVISION"
